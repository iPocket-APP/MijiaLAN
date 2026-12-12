import { bindings, defineConfig, triggers } from "cf/config";
import * as entrypoint from "./src/index.ts" with { type: "cf-worker" };

export default defineConfig(({ mode }) => {
	const nodeEnv = (
		globalThis as { process?: { env?: Record<string, string | undefined> } }
	).process?.env;
	const customDomain =
		nodeEnv?.DIAGNOSTICS_DOMAIN?.trim() ||
		(mode === "production" ? "diagnostics.ipocket.xyz" : undefined);

	return {
		worker: {
			name: "mijialan-diagnostics",
			compatibilityDate: "2026-12-08",
			entrypoint,
			...(customDomain ? { domains: [customDomain] } : {}),
			observability: {
				enabled: false,
				logs: {
					enabled: false,
					invocationLogs: false,
					persist: false,
				},
				traces: {
					enabled: false,
					persist: false,
				},
			},
			triggers: [triggers.scheduled({ schedule: "0 3 * * *" })],
			env: {
				DB: bindings.d1({
					id: "42044362-0b65-4383-b436-4681321ad462",
					name: "mijialan-diagnostics",
				}),
				UPLOAD_LIMITER: bindings.rateLimit({
					namespace: "1001",
					simple: { limit: 1, period: 60 },
				}),
				ADMIN_LIMITER: bindings.rateLimit({
					namespace: "1002",
					simple: { limit: 10, period: 60 },
				}),
				RETENTION_DAYS: bindings.text("30"),
				DAILY_REPORT_LIMIT: bindings.text("500"),
				ADMIN_TOKEN:
					mode === "test"
						? bindings.text("local-vitest-only-admin-passphrase")
						: bindings.secret(),
			},
		},
	};
});
