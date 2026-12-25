/**
 * Pi GPUI bridge.
 *
 * Pi GPUI loads this file with `pi --mode rpc --extension <path>` for its
 * own pi processes only; nothing is installed. It fills gaps in pi's RPC
 * protocol:
 *
 * 1. Moving within the session tree: the app sends
 *    `/pi-gpui-navigate <entryId> [summarize]` as a prompt and reloads the
 *    transcript when pi answers "handled".
 * 2. Usage details for the context popover: the last turn's tokens, the
 *    prompt cache lifetime, whether the provider bills a subscription, and
 *    plan limits from provider response headers. They are published as JSON
 *    through `setStatus("pi-gpui:usage", ...)`, which RPC forwards.
 * 3. Numbered previews for queued edits, computed by pi without writing the file.
 */
import { constants } from "node:fs";
import { open } from "node:fs/promises";
import { createEditToolDefinition, type EditToolInput } from "@earendil-works/pi-coding-agent";

const STATUS_KEY = "pi-gpui:usage";
const EDIT_PREVIEW_STATUS_KEY = "pi-gpui:edit-preview";
const MAX_PREVIEW_BYTES = 100_000;
const MAX_PREVIEW_FILE_BYTES = 2 * 1024 * 1024;

type PlanLimit = { windowMinutes: number; usedPercent: number; resetsAt?: number };

export default function (pi: any) {
	let limits: { provider: string; limits: PlanLimit[] } | undefined;

	pi.registerCommand("pi-gpui-navigate", {
		description: "Internal: used by Pi GPUI to move within the session tree",
		handler: async (args: string, ctx: any) => {
			const [targetId, mode] = args.trim().split(/\s+/);
			if (!targetId) return;
			await ctx.waitForIdle?.();
			await ctx.navigateTree(targetId, { summarize: mode === "summarize" });
		},
	});

	const publish = (ctx: any) => {
		try {
			const model = ctx.model;
			if (!model || !ctx.hasUI) return;
			const branch = ctx.sessionManager.getBranch();
			const last = latestAssistantUsage(branch);
			let touchedAt: number | undefined;
			if (last && last.provider === model.provider && last.model === model.id) {
				touchedAt = last.at;
				for (const entry of branch) {
					if (entry.type !== "usage" || entry.kind !== "cache_warm" || entry.provider !== model.provider) continue;
					const at = Date.parse(entry.timestamp);
					if (Number.isFinite(at) && at > touchedAt) touchedAt = at;
				}
			}
			const retention = process.env.PI_CACHE_RETENTION === "long" ? "long" : "short";
			let subscription = model.provider === "kimi-coding";
			try {
				subscription ||= Boolean(ctx.modelRegistry?.isUsingOAuth?.(model));
			} catch {}
			ctx.ui.setStatus(
				STATUS_KEY,
				JSON.stringify({
					subscription,
					lastTurn: last?.counts,
					cacheSeconds: model.promptCache?.[retention],
					cacheTouchedAt: touchedAt,
					limits: limits && limits.provider === model.provider ? limits.limits : undefined,
				}),
			);
		} catch {}
	};

	pi.on("message_end", async (event: any, ctx: any) => {
		const message = event.message;
		if (ctx.mode !== "rpc" || message.role !== "assistant" || message.stopReason === "aborted" || message.stopReason === "error") return;
		const calls = message.content.filter((block: any) => block.type === "toolCall" && block.name === "edit");
		if (calls.length === 0 || !pi.getAllTools?.().some((tool: any) => tool.name === "edit" && tool.sourceInfo?.source === "builtin")) return;

		// Capture the original file before execution or approval; failure leaves the snippet preview intact.
		for (const call of calls) {
			const diff = await previewEdit(call.id, call.arguments, ctx.cwd, ctx.signal);
			if (diff && !ctx.signal?.aborted) {
				ctx.ui.setStatus(EDIT_PREVIEW_STATUS_KEY, JSON.stringify({ callId: call.id, diff }));
			}
		}
	});

	pi.on("session_start", (_event: unknown, ctx: any) => publish(ctx));
	pi.on("model_select", (_event: unknown, ctx: any) => publish(ctx));
	pi.on("agent_settled", (_event: unknown, ctx: any) => publish(ctx));
	pi.on("after_provider_response", (event: any, ctx: any) => {
		const provider = ctx.model?.provider;
		if (!provider || event.status < 200 || event.status >= 300) return;
		const parsed = parsePlanLimits(event.headers ?? {});
		if (parsed.length === 0) return;
		limits = { provider, limits: parsed };
		publish(ctx);
	});
}

// Use pi's execution path with no filesystem write, preserving its matching and diff semantics.
export async function previewEdit(callId: string, args: unknown, cwd: string, signal?: AbortSignal): Promise<string | undefined> {
	try {
		if (signal?.aborted || typeof createEditToolDefinition !== "function" || Buffer.byteLength(JSON.stringify(args) ?? "") > MAX_PREVIEW_BYTES) return;
		const edit = createEditToolDefinition(cwd, {
			operations: {
				access: async () => {}, // The read-only open checks that the file is accessible.
				readFile: readPreviewFile,
				writeFile: async () => {}, // Never write, even if the replacement validates successfully.
			},
		});
		const cloned = structuredClone(args);
		const input = (edit.prepareArguments?.(cloned) ?? cloned) as EditToolInput;
		const diff = (await edit.execute(callId, input, signal, undefined, undefined)).details?.diff;
		return diff && Buffer.byteLength(diff) <= MAX_PREVIEW_BYTES ? diff : undefined;
	} catch {
		return undefined;
	}
}

async function readPreviewFile(path: string): Promise<Buffer> {
	const file = await open(path, constants.O_RDONLY | constants.O_NONBLOCK);
	try {
		const stat = await file.stat();
		if (!stat.isFile() || stat.size > MAX_PREVIEW_FILE_BYTES) throw new Error("Not a regular preview-sized file");
		const { buffer, bytesRead } = await file.read({ buffer: Buffer.alloc(stat.size + 1) });
		if (bytesRead !== stat.size) throw new Error("File changed while reading the edit preview");
		return buffer.subarray(0, bytesRead);
	} finally {
		await file.close();
	}
}

function latestAssistantUsage(branch: any[]) {
	for (let index = branch.length - 1; index >= 0; index -= 1) {
		const entry = branch[index];
		if (entry?.type !== "message" || entry.message?.role !== "assistant") continue;
		const message = entry.message;
		if (message.stopReason === "aborted" || message.stopReason === "error") continue;
		const { input = 0, output = 0, cacheRead = 0, cacheWrite = 0 } = message.usage ?? {};
		if (input + output + cacheRead + cacheWrite === 0) continue;
		return {
			counts: { input, output, cacheRead, cacheWrite },
			provider: message.provider,
			model: message.model,
			at: message.timestamp,
		};
	}
	return undefined;
}

/** Subscription limits: ChatGPT (Codex) and Claude unified rate-limit headers. */
function parsePlanLimits(raw: Record<string, string>): PlanLimit[] {
	const headers = new Map(Object.entries(raw).map(([name, value]) => [name.toLowerCase(), value]));
	const number = (name: string) => {
		const value = headers.get(name);
		if (value === undefined || value.trim() === "") return undefined;
		const parsed = Number(value);
		return Number.isFinite(parsed) ? parsed : undefined;
	};
	const limits: PlanLimit[] = [];
	for (const slot of ["primary", "secondary"]) {
		const windowMinutes = number(`x-codex-${slot}-window-minutes`);
		const usedPercent = number(`x-codex-${slot}-used-percent`);
		if (!windowMinutes || usedPercent === undefined) continue;
		const resetAt = number(`x-codex-${slot}-reset-at`);
		const resetAfter = number(`x-codex-${slot}-reset-after-seconds`);
		const resetsAt = resetAt ? resetAt * 1000 : resetAfter ? Date.now() + resetAfter * 1000 : undefined;
		limits.push({ windowMinutes, usedPercent, resetsAt });
	}
	for (const [slot, windowMinutes] of [["5h", 300], ["7d", 10080]] as const) {
		const utilization = number(`anthropic-ratelimit-unified-${slot}-utilization`);
		if (utilization === undefined) continue;
		const reset = number(`anthropic-ratelimit-unified-${slot}-reset`);
		limits.push({ windowMinutes, usedPercent: utilization * 100, resetsAt: reset ? reset * 1000 : undefined });
	}
	return limits;
}
