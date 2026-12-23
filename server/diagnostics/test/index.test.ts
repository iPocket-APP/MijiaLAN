import {
	applyD1Migrations,
	createExecutionContext,
	createScheduledController,
	reset,
	waitOnExecutionContext,
} from "cloudflare:test";
import { env, exports } from "cloudflare:workers";
import { beforeEach, describe, expect, it } from "vite-plus/test";
import initSql from "../migrations/0001_init.sql?raw";
import feedbackSql from "../migrations/0002_add_feedback.sql?raw";
import followUpSql from "../migrations/0003_add_followup_link.sql?raw";
import worker from "../src/index.ts";

const ADMIN_TOKEN = "local-vitest-only-admin-passphrase";

const MIGRATIONS = [
	{
		name: "0001_init.sql",
		queries: initSql
			.split(";")
			.map((s) => s.trim())
			.filter((s) => s.length > 0),
	},
	{
		name: "0002_add_feedback.sql",
		queries: feedbackSql
			.split(";")
			.map((s) => s.trim())
			.filter((s) => s.length > 0),
	},
	{
		name: "0003_add_followup_link.sql",
		queries: followUpSql
			.split(";")
			.map((s) => s.trim())
			.filter((s) => s.length > 0),
	},
];

function validReportPayload(overrides: Record<string, unknown> = {}) {
	return {
		schema: 2,
		app: { version: "0.1.5", build: "6" },
		macOS: "15.4.1",
		bridge: "running",
		accessories: 2,
		paired: true,
		keepsMacAwake: false,
		devices: [
			{
				id: "device-1",
				model: "dmaker.fan.p28",
				health: "online",
				homeIncluded: true,
				homeKitSupported: true,
				specType: "urn:miot-spec-v2:device:fan:0000A005:dmaker-p28:1",
				lastError: "UDP timeout talking to [redacted-ip] <script>alert(1)</script>",
				retryFailures: 1,
				isProbing: false,
				readings: [
					{
						id: "p:2:1",
						name: "Switch Status",
						valueKind: "bool",
						code: 0,
					},
				],
				homeKitReadFailures: [
					{
						service: "49",
						characteristic: "25",
						source: "p:2:1 direct",
						status: -70402,
					},
				],
			},
		],
		devicesWithoutSpecs: [
			{
				id: "device-2",
				model: "vendor.light.unbundled",
				specType: "urn:miot-spec-v2:device:light:0000A001:vendor-unbundled:1",
			},
		],
		...overrides,
	};
}

async function postReport(
	body: unknown,
	ip = "203.0.113.10",
	extraHeaders: Record<string, string> = {},
): Promise<Response> {
	return exports.default.fetch("https://diagnostics.ipocket.xyz/api/v1/diagnostics", {
		method: "POST",
		headers: {
			"Content-Type": "application/json; charset=utf-8",
			"CF-Connecting-IP": ip,
			...extraHeaders,
		},
		body: typeof body === "string" ? body : JSON.stringify(body),
	});
}

describe("MijiaLAN diagnostics Worker (privacy-minimized schema 2)", () => {
	beforeEach(async () => {
		await reset();
		await applyD1Migrations(env.DB, MIGRATIONS);
	});

	it("accepts a privacy-minimized report, assigns an MJ-* code, and renders escaped admin views", async () => {
		const uploadRes = await postReport(validReportPayload());
		expect(uploadRes.status).toBe(201);
		const receipt = (await uploadRes.json()) as {
			code: string;
			expiresAt: string;
			retentionDays: number;
		};
		expect(receipt.code).toMatch(
			/^MJ-[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{4}-[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{4}$/,
		);
		expect(receipt.retentionDays).toBe(30);

		const unauthApi = await exports.default.fetch(
			"https://diagnostics.ipocket.xyz/admin/api/reports",
		);
		expect(unauthApi.status).toBe(401);

		const csrfLogin = await exports.default.fetch("https://diagnostics.ipocket.xyz/admin/login", {
			method: "POST",
			headers: {
				Origin: "https://evil.example",
				"Content-Type": "application/x-www-form-urlencoded",
			},
			body: new URLSearchParams({ token: ADMIN_TOKEN }),
		});
		expect(csrfLogin.status).toBe(403);

		const crossSiteNullOrigin = await exports.default.fetch(
			"https://diagnostics.ipocket.xyz/admin/login",
			{
				method: "POST",
				headers: {
					Origin: "null",
					"Sec-Fetch-Site": "cross-site",
					"Content-Type": "application/x-www-form-urlencoded",
				},
				body: new URLSearchParams({ token: ADMIN_TOKEN }),
			},
		);
		expect(crossSiteNullOrigin.status).toBe(403);

		const loginRes = await exports.default.fetch("https://diagnostics.ipocket.xyz/admin/login", {
			method: "POST",
			redirect: "manual",
			headers: {
				Origin: "null",
				"Sec-Fetch-Site": "same-origin",
				"Content-Type": "application/x-www-form-urlencoded",
			},
			body: new URLSearchParams({ token: ADMIN_TOKEN }),
		});
		expect(loginRes.status).toBe(303);
		const setCookie = loginRes.headers.get("set-cookie") ?? "";
		expect(setCookie).toContain("__Host-mijialan_diag_admin=");
		const cookiePair = setCookie.split(";")[0] ?? "";

		const detailHtmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${receipt.code.toLowerCase()}`,
			{ headers: { Cookie: cookiePair } },
		);
		expect(detailHtmlRes.status).toBe(200);
		expect(detailHtmlRes.headers.get("content-security-policy")).toContain("script-src 'none'");
		const html = await detailHtmlRes.text();
		expect(html).toContain(receipt.code);
		expect(html).toContain("&lt;script&gt;alert(1)&lt;/script&gt;");
		expect(html).not.toContain("<script>alert(1)</script>");
		expect(html).toContain("-70402");

		const apiDel = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports/${receipt.code}`,
			{
				method: "DELETE",
				headers: { Authorization: `Bearer ${ADMIN_TOKEN}` },
			},
		);
		expect(apiDel.status).toBe(200);
	});

	it("strictly rejects custom device names, live reading values, schema 1, raw DIDs, tokens, IPs, and MACs", async () => {
		// Reject legacy schema 1
		expect((await postReport(validReportPayload({ schema: 1 }), "198.51.100.10")).status).toBe(400);

		// Reject custom device name field
		const withDeviceName = validReportPayload();
		(withDeviceName.devices[0] as Record<string, unknown>).name = "客厅插座";
		expect((await postReport(withDeviceName, "198.51.100.11")).status).toBe(400);

		// Reject live reading value field
		const withLiveValue = validReportPayload();
		(withLiveValue.devices[0]!.readings[0] as Record<string, unknown>).value = "23.5";
		expect((await postReport(withLiveValue, "198.51.100.12")).status).toBe(400);

		// Raw cloud DID instead of device-N
		const rawDidPayload = validReportPayload();
		rawDidPayload.devices[0]!.id = "108472912";
		expect((await postReport(rawDidPayload, "198.51.100.2")).status).toBe(400);

		// Leaked 32-hex miIO token inside error string
		const leakedToken = validReportPayload();
		leakedToken.devices[0]!.lastError = "token=00112233445566778899aabbccddeeff";
		expect((await postReport(leakedToken, "198.51.100.3")).status).toBe(400);

		// Leaked LAN IPv4 address
		const leakedIp = validReportPayload();
		leakedIp.devices[0]!.lastError = "connect 192.168.31.57 failed";
		expect((await postReport(leakedIp, "198.51.100.4")).status).toBe(400);

		// Leaked MAC address
		const leakedMac = validReportPayload();
		leakedMac.devices[0]!.lastError = "Fan AA:BB:CC:DD:EE:FF";
		expect((await postReport(leakedMac, "198.51.100.5")).status).toBe(400);

		// Compressed body rejected
		expect(
			(
				await postReport(validReportPayload(), "198.51.100.6", {
					"Content-Encoding": "gzip",
				})
			).status,
		).toBe(415);

		// 120 KiB body is now accepted within the raised 256 KiB cap
		const mediumLarge = validReportPayload({
			devices: Array.from({ length: 85 }, (_, i) => ({
				id: `device-${i + 1}`,
				model: `yeelink.light.color${(i % 9) + 1}`,
				health: "online",
				homeIncluded: true,
				homeKitSupported: true,
				specType: `urn:miot-spec-v2:device:light:0000A001:yeelink-color${(i % 9) + 1}:1`,
				readings: Array.from({ length: 18 }, (__, r) => ({
					id: `p:2:${r + 1}`,
					name: `Property Label Number ${r + 1}`,
					valueKind: "number",
					code: 0,
				})),
				homeKitReadFailures: [],
			})),
		});
		const mediumJson = JSON.stringify(mediumLarge);
		expect(mediumJson.length).toBeGreaterThan(64 * 1024);
		expect(mediumJson.length).toBeLessThan(256 * 1024);
		expect((await postReport(mediumJson, "198.51.100.68")).status).toBe(201);

		// > 256 KiB body rejected with 413
		const huge = JSON.stringify({
			...validReportPayload(),
			bridge: "x".repeat(265 * 1024),
		});
		expect((await postReport(huge, "198.51.100.7")).status).toBe(413);
	});

	it("enforces 1-request-per-minute per-IP edge rate limiting", async () => {
		const ip = "203.0.113.99";
		const first = await postReport(validReportPayload(), ip);
		expect(first.status).toBe(201);

		const second = await postReport(validReportPayload(), ip);
		expect(second.status).toBe(429);
		expect(second.headers.get("retry-after")).toBe("60");
	});

	it("accepts cross-platform Rust reports (windows/linux/nas)", async () => {
		const winRes = await postReport(
			validReportPayload({ platform: "windows", macOS: "10.0.22631" }),
			"198.51.100.88",
		);
		expect(winRes.status).toBe(201);
		const { code } = (await winRes.json()) as { code: string };
		const apiGet = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports/${code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const detail = (await apiGet.json()) as { macos: string };
		expect(detail.macos).toBe("Windows 10.0.22631");
	});

	it("accepts user issue feedback, auto-redacts PII/secrets in free text, and supports admin filtering", async () => {
		// Pure diagnostic report without feedback (0.5.0 compatibility)
		const plainRes = await postReport(validReportPayload(), "198.51.100.40");
		expect(plainRes.status).toBe(201);
		const plainReceipt = (await plainRes.json()) as { code: string };

		// Feedback report containing accidental IP, token, email, setup code, phone/DID, and XSS payload
		const fbRes = await postReport(
			validReportPayload({
				feedback: {
					category: "pairing",
					message:
						"扫码 X-HM://0024ABCD1234 或输 123-45-678 连不上 192.168.1.25，token 00112233445566778899aabbccddeeff，邮箱 user@example.com 手机 13812345678 <img src=x onerror=alert(1)>",
				},
			}),
			"198.51.100.41",
		);
		expect(fbRes.status).toBe(201);
		const fbReceipt = (await fbRes.json()) as { code: string };

		// Invalid feedback category rejected
		const badCatRes = await postReport(
			validReportPayload({
				feedback: { category: "unknown_cat", message: "test" },
			}),
			"198.51.100.42",
		);
		expect(badCatRes.status).toBe(400);

		// Oversized feedback message (> 500 chars) rejected
		const tooLongRes = await postReport(
			validReportPayload({
				feedback: { category: "other", message: "啊".repeat(501) },
			}),
			"198.51.100.43",
		);
		expect(tooLongRes.status).toBe(400);

		// Verify sanitized storage via JSON admin API
		const detailRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports/${fbReceipt.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(detailRes.status).toBe(200);
		const detail = (await detailRes.json()) as {
			feedback_category: string;
			feedback_message: string;
			payload: { feedback?: { category?: string; message?: string } };
		};
		expect(detail.feedback_category).toBe("pairing");
		expect(detail.feedback_message).not.toContain("192.168.1.25");
		expect(detail.feedback_message).not.toContain("00112233445566778899aabbccddeeff");
		expect(detail.feedback_message).not.toContain("user@example.com");
		expect(detail.feedback_message).not.toContain("13812345678");
		expect(detail.feedback_message).not.toContain("123-45-678");
		expect(detail.feedback_message).not.toContain("X-HM://");
		expect(detail.feedback_message).toContain("[redacted-ip]");
		expect(detail.feedback_message).toContain("[redacted-email]");
		expect(detail.payload.feedback?.category).toBe("pairing");

		// Verify ?feedback=1 filter returns only the feedback report
		const filteredRes = await exports.default.fetch(
			"https://diagnostics.ipocket.xyz/admin/api/reports?feedback=1",
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const filtered = (await filteredRes.json()) as {
			reports: { code: string }[];
		};
		expect(filtered.reports.map((r) => r.code)).toEqual([fbReceipt.code]);
		expect(filtered.reports.map((r) => r.code)).not.toContain(plainReceipt.code);

		// Verify HTML rendering escapes feedback XSS and renders category label
		const htmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${fbReceipt.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const html = await htmlRes.text();
		expect(html).toContain("家庭配对");
		expect(html).toContain("&lt;img src=x onerror=alert(1)&gt;");
		expect(html).not.toContain("<img src=x onerror=alert(1)>");
	});

	it("purges expired reports on the scheduled cron trigger", async () => {
		const res = await postReport(validReportPayload(), "203.0.113.77");
		const { code } = (await res.json()) as { code: string };

		await env.DB.prepare("UPDATE diagnostic_reports SET expires_at = ?1 WHERE code = ?2")
			.bind("2020-01-01T00:00:00.000Z", code)
			.run();

		const controller = createScheduledController({ cron: "0 3 * * *" });
		const ctx = createExecutionContext();
		await worker.scheduled(controller, env, ctx);
		await waitOnExecutionContext(ctx);

		const check = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports/${code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(check.status).toBe(404);
	});

	it("accepts 0.5.2 zero-privacy technical diagnostics (findings, lan, home topology, recentCommands, validationReason) while blocking private subfields", async () => {
		const base = validReportPayload();
		const enriched = {
			...base,
			findings: ["commandUnansweredWhileOnline", "homeKitPairingAttempt:noSetupOrNewTCPObserved"],
			devices: [
				{
					...base.devices[0]!,
					lan: {
						readMethod: "get_properties",
						firmware: "2.1.8_0020",
						probeFailure: "helloWithoutEncryptedReply",
						discoveryMatched: true,
						reads: 42,
						failures: 2,
						timeouts: 1,
						batchLimit: 7,
						suppressedProperties: 1,
						backoffSeconds: 60,
					},
					home: {
						services: [
							{ type: "Lightbulb", primary: true, sources: ["p:2:1 direct", "p:2:2 direct"] },
							{ type: "Fan v2", primary: false, sources: ["p:3:1 active", "p:3:2 fanLevel"] },
						],
						excludedCount: 1,
						omittedCount: 0,
					},
					recentCommands: [
						{
							source: "appleHome",
							capability: "a:2:1",
							outcome: "failed",
							errorCode: "unanswered",
						},
					],
					readings: [
						{
							id: "p:3:1",
							name: "Wake Up Time",
							valueKind: "none",
							code: 0,
							error: "设备返回的数值高于规格上限",
							validationReason: "aboveMaximum",
						},
					],
				},
			],
		};

		const res = await postReport(enriched, "198.51.100.90");
		expect(res.status).toBe(201);
		const { code } = (await res.json()) as { code: string };

		const htmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(htmlRes.status).toBe(200);
		const html = await htmlRes.text();
		expect(html).toContain("commandUnansweredWhileOnline");
		expect(html).toContain("helloWithoutEncryptedReply");
		expect(html).toContain("Fan v2");
		expect(html).toContain("aboveMaximum");
		expect(html).toContain("1 条控制失败");

		// Reject leaked service name inside home.services
		const withHomeName = structuredClone(enriched);
		(withHomeName.devices[0]!.home.services[0] as Record<string, unknown>).name = "主卧吊扇";
		expect((await postReport(withHomeName, "198.51.100.91")).status).toBe(400);

		// Reject raw request payload inside recentCommands
		const withRawRequest = structuredClone(enriched);
		(withRawRequest.devices[0]!.recentCommands[0] as Record<string, unknown>).request =
			'set_properties [{"value":25}]';
		expect((await postReport(withRawRequest, "198.51.100.92")).status).toBe(400);

		// Reject free-form text in findings array
		const withBadFinding = structuredClone(enriched);
		withBadFinding.findings = ["not a valid enum code!"];
		expect((await postReport(withBadFinding, "198.51.100.93")).status).toBe(400);
	});

	it("accepts 0.5.3 network/protocol/discovery/homeKit summaries and folded offline metrics while blocking private fields", async () => {
		const base = validReportPayload();
		const v053 = {
			...base,
			findings: ["bluetoothMeshUnsupported", "deviceOnDifferentSubnet", "vpnTunnelActive"],
			network: {
				ipv4Interfaces: 1,
				utunActive: true,
				multipleDeviceSubnets: true,
				duplicateHostCount: 2,
			},
			lanDiscovery: {
				outcome: "completed",
				respondingCount: 3,
				matchedCount: 1,
				addressChangedCount: 0,
			},
			homeKit: {
				bonjourSelfVisible: true,
				controllerCount: 2,
				recentTCPConnections: 5,
				failedRequests: 0,
			},
			skippedDevices: [
				{ model: "scc.switch.bln24", reason: "bluetoothMesh", count: 3 },
				{ model: "xiaomi.ir.v1", reason: "infraredVirtual", count: 1 },
			],
			devices: [
				{
					...base.devices[0]!,
					model: "scc.curtain.ct09",
					health: "offline",
					protocol: {
						specAccess: "gattOnly",
						cloudPid: 16,
						addedVia: "cloud",
					},
					findings: ["bluetoothMeshUnsupported", "deviceOnDifferentSubnet"],
					readableCount: 33,
					unreadCount: 33,
					offlineReadFailureCount: 12,
					lan: {
						readMethod: "get_properties",
						probeFailure: "timeout",
						discoveryMatched: false,
						subnetRelation: "differentSubnet",
					},
					readings: [],
					homeKitReadFailures: [],
				},
			],
			devicesWithoutSpecs: [
				{
					id: "device-2",
					model: "vendor.plug.v2",
					cloudPid: 0,
					addedVia: "manual",
					discoveryMatched: false,
					probeFailure: "hostUnreachable",
					subnetRelation: "sameSubnet",
				},
			],
		};

		const res = await postReport(v053, "198.51.100.120");
		expect(res.status).toBe(201);
		const { code } = (await res.json()) as { code: string };

		const htmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(htmlRes.status).toBe(200);
		const html = await htmlRes.text();
		expect(html).toContain("TUN/VPN 开启");
		expect(html).toContain("跨子网");
		expect(html).toContain("spec:gattOnly");
		expect(html).toContain("pid:16");
		expect(html).toContain("bluetoothMesh");
		expect(html).toContain("离线折叠 12 项 -70402");
		expect(html).toContain("未读空项 33");

		// Reject leaked custom name or DID in skippedDevices
		const leakedSkip = structuredClone(v053);
		(leakedSkip.skippedDevices[0] as Record<string, unknown>).name = "主卧四键开关";
		expect((await postReport(leakedSkip, "198.51.100.121")).status).toBe(400);

		// Reject leaked interface IP inside network summary
		const leakedNet = structuredClone(v053);
		(leakedNet.network as Record<string, unknown>).ip = "192.168.31.10";
		expect((await postReport(leakedNet, "198.51.100.122")).status).toBe(400);

		// Reject invalid subnetRelation enum
		const badSubnet = structuredClone(v053);
		(badSubnet.devices[0]!.lan as Record<string, unknown>).subnetRelation = "192.168.31.0/24";
		expect((await postReport(badSubnet, "198.51.100.123")).status).toBe(400);
	});

	it("supports stateless one-way followUp parentCode linkage and admin before/after diffs with zero tokens or status endpoints", async () => {
		// 1. Initial submission on v0.5.3 with two findings and an offline device
		const initialPayload = validReportPayload({
			app: { version: "0.5.3", build: "54" },
			findings: ["deviceOnDifferentSubnet", "propertyAckTimeout"],
			devices: [
				{
					...validReportPayload().devices[0]!,
					health: "offline",
				},
			],
		});
		const firstRes = await postReport(initialPayload, "198.51.100.150");
		expect(firstRes.status).toBe(201);
		const firstReceipt = (await firstRes.json()) as Record<string, unknown> & {
			code: string;
			expiresAt: string;
		};
		expect(firstReceipt.code).toMatch(
			/^MJ-[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{4}-[23456789ABCDEFGHJKLMNPQRSTUVWXYZ]{4}$/,
		);
		expect(firstReceipt.followUpToken).toBeUndefined();

		// 2. Status polling endpoint does not exist (purely one-way inbox)
		const statusRes = await exports.default.fetch(
			"https://diagnostics.ipocket.xyz/api/v1/diagnostics/status",
			{
				method: "POST",
				headers: {
					"Content-Type": "application/json",
					"CF-Connecting-IP": "198.51.100.151",
				},
				body: JSON.stringify({ code: firstReceipt.code }),
			},
		);
		expect(statusRes.status).toBe(404);

		// 3. Rejects unexpected keys such as legacy followUpToken inside followUp
		const withUnexpectedToken = validReportPayload({
			app: { version: "0.5.4", build: "55" },
			followUp: {
				parentCode: firstReceipt.code,
				followUpToken: "mjf_23456789ABCDEFGHJKLMNPQR",
				outcome: "still_reproducing",
			},
		});
		expect((await postReport(withUnexpectedToken, "198.51.100.152")).status).toBe(400);

		// 4. Post-update follow-up report: one finding resolved, one persists, one new finding
		const followUpPayload = validReportPayload({
			app: { version: "0.5.4", build: "55" },
			findings: ["propertyAckTimeout", "commandUnansweredWhileOnline"],
			followUp: {
				parentCode: firstReceipt.code.toLowerCase(),
				outcome: "still_reproducing",
				previousAppVersion: "0.5.3",
				previousFindings: ["deviceOnDifferentSubnet", "propertyAckTimeout"],
				resolvedFindings: ["deviceOnDifferentSubnet"],
			},
			devices: [
				{
					...validReportPayload().devices[0]!,
					health: "online",
					homeKitReadFailures: [],
				},
			],
			devicesWithoutSpecs: [],
		});
		const followUpRes = await postReport(followUpPayload, "198.51.100.153");
		expect(followUpRes.status).toBe(201);
		const followUpReceipt = (await followUpRes.json()) as {
			code: string;
			parentCode: string;
		};
		expect(followUpReceipt.parentCode).toBe(firstReceipt.code);

		// 5. Admin HTML renders Before/After diff on child report and follow-up table on parent report
		const childHtmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${followUpReceipt.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const childHtml = await childHtmlRes.text();
		expect(childHtml).toContain("复检前后对比");
		expect(childHtml).toContain("0.5.3 (54)");
		expect(childHtml).toContain("0.5.4 (55)");
		expect(childHtml).toContain("✓ deviceOnDifferentSubnet");
		expect(childHtml).toContain("⚠ propertyAckTimeout");
		expect(childHtml).toContain("+ commandUnansweredWhileOnline");
		expect(childHtml).not.toContain("修复状态与客户端进度回复");

		const parentHtmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${firstReceipt.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const parentHtml = await parentHtmlRes.text();
		expect(parentHtml).toContain("后续复检跟进记录");
		expect(parentHtml).toContain(followUpReceipt.code);

		// Searching by parent code or ?followup=1 filter works
		const searchRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports?q=${encodeURIComponent(firstReceipt.code)}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const searchJson = (await searchRes.json()) as { reports: { code: string }[] };
		expect(searchJson.reports.map((r) => r.code)).toContain(firstReceipt.code);
		expect(searchJson.reports.map((r) => r.code)).toContain(followUpReceipt.code);

		const followUpFilterRes = await exports.default.fetch(
			"https://diagnostics.ipocket.xyz/admin/api/reports?followup=1",
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		const followUpFilterJson = (await followUpFilterRes.json()) as { reports: { code: string }[] };
		expect(followUpFilterJson.reports.map((r) => r.code)).toEqual([followUpReceipt.code]);
	});

	it("accepts Windows real OS versions and new LAN discovery / skip reason enums", async () => {
		const payload = validReportPayload({
			platform: "windows",
			macOS: "10.0.22631",
			findings: ["lanDiscoveryBlocked", "importedOfflineInCloud"],
			lanDiscovery: {
				outcome: "failed",
				failureKind: "permissionDenied",
			},
			skippedDevices: [
				{ model: "xiaomi.router.rd08", reason: "unsupportedLanCategory", count: 1 },
				{ model: "yeelink.light.lamp4", reason: "otherHome", count: 3 },
			],
			devices: [
				{
					...validReportPayload().devices[0]!,
					health: "offline",
					lan: {
						probeFailure: "portRefused",
						discoveryMatched: false,
						subnetRelation: "sameSubnet",
					},
					readings: [],
					homeKitReadFailures: [],
				},
			],
			devicesWithoutSpecs: [],
		});
		const res = await postReport(payload, "198.51.100.199");
		expect(res.status).toBe(201);
		const receipt = (await res.json()) as { code: string };
		const detailRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/api/reports/${receipt.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(detailRes.status).toBe(200);
		const detail = (await detailRes.json()) as { macos: string; payload: { macOS: string } };
		expect(detail.macos).toBe("Windows 10.0.22631");
		expect(detail.payload.macOS).toBe("10.0.22631");
	});

	it("accepts homeKitPairingHomeResult findings and ignores session-transient pairing codes in followUp diffs", async () => {
		const parentRes = await postReport(
			validReportPayload({
				app: { version: "0.5.5", build: "56" },
				findings: [
					"homeKitResetOutcome:bridgeRunning",
					"homeKitPairingAttempt:accessoryDatabaseSubmittedToSocket",
					"homeKitPairingHomeResult:otherError",
				],
			}),
			"198.51.100.210",
		);
		expect(parentRes.status).toBe(201);
		const parent = (await parentRes.json()) as { code: string };

		const childRes = await postReport(
			validReportPayload({
				app: { version: "0.5.6", build: "57" },
				findings: [],
				followUp: {
					parentCode: parent.code,
					outcome: "still_reproducing",
					previousAppVersion: "0.5.5",
				},
			}),
			"198.51.100.211",
		);
		expect(childRes.status).toBe(201);
		const child = (await childRes.json()) as { code: string };

		const childHtmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${child.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(childHtmlRes.status).toBe(200);
		const childHtml = await childHtmlRes.text();
		expect(childHtml).toContain("复检前后对比");
		expect(childHtml).toContain("前后两次快照均无异常线索差异");
		expect(childHtml).not.toContain("✓ homeKitPairingHomeResult:otherError");
		expect(childHtml).not.toContain("✓ homeKitResetOutcome:bridgeRunning");

		// When the parent had only transient findings (so filtered baseline is empty) and a follow-up introduces
		// a new persistent finding, the diff must still surface it as a newly appeared finding.
		const childWithNewFindingRes = await postReport(
			validReportPayload({
				app: { version: "0.5.6", build: "57" },
				findings: ["deviceOnDifferentSubnet"],
				followUp: {
					parentCode: parent.code,
					outcome: "still_reproducing",
					previousAppVersion: "0.5.5",
				},
			}),
			"198.51.100.212",
		);
		expect(childWithNewFindingRes.status).toBe(201);
		const childWithNewFinding = (await childWithNewFindingRes.json()) as { code: string };

		const childWithNewHtmlRes = await exports.default.fetch(
			`https://diagnostics.ipocket.xyz/admin/reports/${childWithNewFinding.code}`,
			{ headers: { Authorization: `Bearer ${ADMIN_TOKEN}` } },
		);
		expect(childWithNewHtmlRes.status).toBe(200);
		const childWithNewHtml = await childWithNewHtmlRes.text();
		expect(childWithNewHtml).toContain("+ deviceOnDifferentSubnet");
		expect(childWithNewHtml).not.toContain("前后两次快照均无异常线索差异");
		expect(childWithNewHtml).not.toContain("✓ homeKitPairingHomeResult:otherError");
	});
});
