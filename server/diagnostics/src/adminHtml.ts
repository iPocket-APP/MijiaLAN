import type {
	DiagnosticReportDetailRow,
	DiagnosticReportSummaryRow,
	RelatedDiagnosticReports,
} from "./store.ts";
import type { DiagnosticReportPayload } from "./validation.ts";

function formatOsLabel(raw: string): string {
	return /^(?:Windows|Linux|NAS)\b/i.test(raw) ? raw : `macOS ${raw}`;
}

const FEEDBACK_CATEGORY_LABELS: Readonly<Record<string, string>> = {
	pairing: "家庭配对",
	offline: "设备离线",
	control: "控制无响应",
	status: "状态显示异常",
	other: "其他问题",
};

export function formatFeedbackCategory(raw: string | undefined): string {
	if (!raw) return "问题反馈";
	return FEEDBACK_CATEGORY_LABELS[raw] ?? raw;
}

function truncateText(text: string, maxChars: number): string {
	const chars = Array.from(text.replace(/\s+/g, " ").trim());
	if (chars.length <= maxChars) return chars.join("");
	return `${chars.slice(0, maxChars).join("")}…`;
}

export function escapeHtml(value: string | number | boolean | null | undefined): string {
	return String(value ?? "")
		.replaceAll("&", "&amp;")
		.replaceAll("<", "&lt;")
		.replaceAll(">", "&gt;")
		.replaceAll('"', "&quot;")
		.replaceAll("'", "&#39;");
}

const BASE_STYLES = `
:root {
	color-scheme: light dark;
	--bg: #f5f5f7;
	--card: #ffffff;
	--border: rgba(0, 0, 0, 0.09);
	--fg: #1d1d1f;
	--muted: #6e6e73;
	--accent: #0071e3;
	--ok-bg: rgba(40, 167, 69, 0.14);
	--ok-fg: #1e7e34;
	--warn-bg: rgba(255, 149, 0, 0.16);
	--warn-fg: #b25e00;
	--err-bg: rgba(255, 59, 48, 0.14);
	--err-fg: #c5221f;
	--info-bg: rgba(0, 113, 227, 0.12);
	--info-fg: #0066cc;
	--code-bg: rgba(127, 127, 127, 0.12);
}
@media (prefers-color-scheme: dark) {
	:root {
		--bg: #121214;
		--card: #1c1c1e;
		--border: rgba(255, 255, 255, 0.11);
		--fg: #f5f5f7;
		--muted: #98989d;
		--accent: #2997ff;
		--ok-bg: rgba(48, 209, 88, 0.16);
		--ok-fg: #30d158;
		--warn-bg: rgba(255, 159, 10, 0.18);
		--warn-fg: #ff9f0a;
		--err-bg: rgba(255, 69, 58, 0.18);
		--err-fg: #ff6961;
		--info-bg: rgba(41, 151, 255, 0.2);
		--info-fg: #64b5ff;
		--code-bg: rgba(255, 255, 255, 0.09);
	}
}
* { box-sizing: border-box; }
body {
	margin: 0;
	padding: 24px 16px 48px;
	background: var(--bg);
	color: var(--fg);
	font: 14px/1.5 -apple-system, BlinkMacSystemFont, "SF Pro Text", system-ui, sans-serif;
}
.container { max-width: 1160px; margin: 0 auto; }
.header {
	display: flex;
	flex-wrap: wrap;
	align-items: center;
	justify-content: space-between;
	gap: 12px;
	margin-bottom: 18px;
}
h1 { font-size: 20px; font-weight: 650; margin: 0; }
h2 { font-size: 15px; font-weight: 600; margin: 0 0 10px; }
.card {
	background: var(--card);
	border: 1px solid var(--border);
	border-radius: 12px;
	padding: 16px;
	margin-bottom: 14px;
}
.muted { color: var(--muted); font-size: 12.5px; }
.mono { font-family: ui-monospace, "SF Mono", Menlo, monospace; font-size: 12.5px; }
.badge {
	display: inline-block;
	padding: 2px 8px;
	border-radius: 999px;
	font-size: 11.5px;
	font-weight: 600;
	background: var(--code-bg);
}
.badge-ok { background: var(--ok-bg); color: var(--ok-fg); }
.badge-warn { background: var(--warn-bg); color: var(--warn-fg); }
.badge-err { background: var(--err-bg); color: var(--err-fg); }
.badge-info { background: var(--info-bg); color: var(--info-fg); }
a { color: var(--accent); text-decoration: none; }
a:hover { text-decoration: underline; }
input[type="text"], input[type="password"], select, textarea {
	background: var(--bg);
	color: var(--fg);
	border: 1px solid var(--border);
	border-radius: 8px;
	padding: 7px 11px;
	font-size: 13px;
	font-family: inherit;
}
textarea {
	width: 100%;
	resize: vertical;
	line-height: 1.45;
}
button, .btn {
	display: inline-flex;
	align-items: center;
	justify-content: center;
	background: var(--accent);
	color: #fff;
	border: none;
	border-radius: 8px;
	padding: 7px 13px;
	font-size: 13px;
	font-weight: 550;
	cursor: pointer;
	text-decoration: none;
}
button.secondary, .btn.secondary {
	background: var(--code-bg);
	color: var(--fg);
}
button.danger {
	background: var(--err-bg);
	color: var(--err-fg);
}
table {
	width: 100%;
	border-collapse: collapse;
	font-size: 13px;
}
th, td {
	text-align: left;
	padding: 9px 10px;
	border-bottom: 1px solid var(--border);
	vertical-align: top;
}
th { color: var(--muted); font-weight: 550; font-size: 12px; }
tr:last-child td { border-bottom: none; }
.grid {
	display: grid;
	grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
	gap: 10px;
}
.kv-label { color: var(--muted); font-size: 11.5px; }
.kv-val { font-weight: 550; margin-top: 2px; word-break: break-word; }
pre {
	background: var(--bg);
	border: 1px solid var(--border);
	border-radius: 8px;
	padding: 12px;
	overflow-x: auto;
	font-size: 12px;
	margin: 8px 0 0;
}
.toolbar { display: flex; flex-wrap: wrap; gap: 8px; align-items: center; }
`;

function layout(title: string, bodyHtml: string): string {
	return `<!doctype html>
<html lang="zh-Hans">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escapeHtml(title)} · MijiaLAN Diagnostics</title>
<style>${BASE_STYLES}</style>
</head>
<body>
<div class="container">
${bodyHtml}
</div>
</body>
</html>`;
}

export function renderLoginPage(errorMessage?: string): string {
	const errHtml = errorMessage
		? `<p class="badge badge-err" style="display:block;padding:8px 12px;border-radius:8px;margin-bottom:12px;">${escapeHtml(errorMessage)}</p>`
		: "";
	return layout(
		"管理员登录",
		`<div class="card" style="max-width:400px;margin:56px auto;">
			<h1 style="margin-bottom:6px;">MijiaLAN 诊断管理</h1>
			<p class="muted" style="margin-top:0;margin-bottom:16px;">仅接收用户手动发送的零隐私技术元数据（不含设备名称、实时读数、ID 或网络地址）。</p>
			${errHtml}
			<form method="post" action="/admin/login" style="display:flex;flex-direction:column;gap:10px;">
				<input type="password" name="token" placeholder="输入 ADMIN_TOKEN" autocomplete="current-password" required autofocus>
				<button type="submit">进入诊断台</button>
			</form>
		</div>`,
	);
}

function buildDashboardHref(query: string, onlyFeedback: boolean, onlyFollowUp = false): string {
	const params = new URLSearchParams();
	if (query) params.set("q", query);
	if (onlyFeedback) params.set("feedback", "1");
	if (onlyFollowUp) params.set("followup", "1");
	const qs = params.toString();
	return qs ? `/admin?${qs}` : "/admin";
}

export function renderDashboardPage(
	rows: DiagnosticReportSummaryRow[],
	query: string,
	onlyFeedback = false,
	onlyFollowUp = false,
): string {
	const tableRows =
		rows.length === 0
			? `<tr><td colspan="7" class="muted" style="text-align:center;padding:28px;">暂无匹配的诊断报告</td></tr>`
			: rows
					.map((r) => {
						const pairedBadge = r.paired
							? `<span class="badge badge-ok">已配对</span>`
							: `<span class="badge badge-warn">未配对</span>`;
						const offlineBadge =
							r.offline_count > 0
								? `<span class="badge badge-warn">${r.offline_count} 离线</span>`
								: "";
						const failBadge =
							r.failure_count > 0
								? `<span class="badge badge-err">${r.failure_count} 感叹号</span>`
								: "";
						const missingBadge =
							r.missing_spec_count > 0
								? `<span class="badge badge-warn">${r.missing_spec_count} 缺规格</span>`
								: "";
						const hasFeedback = Boolean(r.feedback_category || r.feedback_message);
						const feedbackCell = hasFeedback
							? `<div>
								<span class="badge badge-info">💬 ${escapeHtml(formatFeedbackCategory(r.feedback_category))}</span>
								${r.feedback_message ? `<div style="margin-top:4px;max-width:280px;word-break:break-word;">${escapeHtml(truncateText(r.feedback_message, 68))}</div>` : ""}
							</div>`
							: `<span class="muted">—</span>`;
						const followUpInfo = r.parent_code
							? `<div class="muted" style="margin-top:4px;font-size:11.5px;">
								↪ 关联 <a class="mono" href="/admin/reports/${encodeURIComponent(r.parent_code)}">${escapeHtml(r.parent_code)}</a>
								${
									r.follow_up_outcome === "verified_fixed"
										? `<span class="badge badge-ok">已修复</span>`
										: r.follow_up_outcome === "still_reproducing"
											? `<span class="badge badge-warn">仍复现</span>`
											: ""
								}
							</div>`
							: "";
						return `<tr>
							<td>
								<div class="toolbar">
									<a class="mono" href="/admin/reports/${encodeURIComponent(r.code)}"><strong>${escapeHtml(r.code)}</strong></a>
								</div>
								${followUpInfo}
							</td>
							<td class="mono muted">${escapeHtml(r.day)}</td>
							<td>${escapeHtml(r.app_version)} (${escapeHtml(r.build)})<div class="muted">${escapeHtml(formatOsLabel(r.macos))}</div></td>
							<td>${feedbackCell}</td>
							<td>${pairedBadge} <span class="muted">${escapeHtml(r.bridge_status)}</span></td>
							<td>
								<span class="badge">${r.device_count} 台</span>
								${offlineBadge} ${failBadge} ${missingBadge}
							</td>
							<td class="mono muted">${escapeHtml(r.models_summary || "—")}</td>
						</tr>`;
					})
					.join("\n");

	return layout(
		"诊断报告列表",
		`<div class="header">
			<div>
				<h1>MijiaLAN 诊断台</h1>
				<div class="muted">零隐私模式：不含设备自定义名称、房间、实时读数值、DID 或网络地址 · 到期自动物理删除</div>
			</div>
			<div class="toolbar">
				<a class="btn ${!onlyFeedback && !onlyFollowUp ? "" : "secondary"}" href="${escapeHtml(buildDashboardHref(query, false, false))}">全部</a>
				<a class="btn ${onlyFeedback ? "" : "secondary"}" href="${escapeHtml(buildDashboardHref(query, true, false))}">💬 仅看问题反馈</a>
				<a class="btn ${onlyFollowUp ? "" : "secondary"}" href="${escapeHtml(buildDashboardHref(query, false, true))}">🔄 仅看复检跟进</a>
				<form method="get" action="/admin" class="toolbar">
					${onlyFeedback ? `<input type="hidden" name="feedback" value="1">` : ""}
					${onlyFollowUp ? `<input type="hidden" name="followup" value="1">` : ""}
					<input type="text" name="q" value="${escapeHtml(query)}" placeholder="搜索诊断码、型号或反馈描述" style="min-width:230px;">
					<button type="submit" class="secondary">查询</button>
					${query || onlyFeedback || onlyFollowUp ? `<a class="btn secondary" href="/admin">重置</a>` : ""}
				</form>
				<form method="post" action="/admin/logout">
					<button type="submit" class="secondary">退出</button>
				</form>
			</div>
		</div>
		<div class="card" style="padding:6px 12px;">
			<table>
				<thead>
					<tr>
						<th>诊断码</th>
						<th>接收日期 (UTC)</th>
						<th>客户端环境</th>
						<th>问题反馈</th>
						<th>家庭桥接</th>
						<th>设备状态</th>
						<th>主要型号</th>
					</tr>
				</thead>
				<tbody>${tableRows}</tbody>
			</table>
		</div>`,
	);
}

function renderCountDelta(before: number, after: number, unit = ""): string {
	if (before === after) {
		return `<span class="mono">${after}${unit}</span> <span class="muted">（无变化）</span>`;
	}
	const improved = after < before;
	const cls = improved ? "badge-ok" : "badge-err";
	const sign = after > before ? `+${after - before}` : `${after - before}`;
	return `<span class="mono">${before}${unit} → <strong>${after}${unit}</strong></span> <span class="badge ${cls} mono">${sign}</span>`;
}

function isSessionTransientFinding(code: string): boolean {
	return (
		code === "homeKitPairingAttempt" ||
		code.startsWith("homeKitPairingAttempt:") ||
		code.startsWith("homeKitPairingHomeResult:") ||
		code === "homeKitResetOutcome" ||
		code.startsWith("homeKitResetOutcome:") ||
		code === "homeKitResetFailed"
	);
}

function renderFollowUpAndDiffSection(
	row: DiagnosticReportDetailRow,
	payload: DiagnosticReportPayload,
	related?: RelatedDiagnosticReports,
): string {
	const sections: string[] = [];
	const followUp = payload.followUp;
	const parentCode = row.parent_code || followUp?.parentCode || "";

	if (parentCode) {
		const parent = related?.parent ?? null;
		let parentPayload: DiagnosticReportPayload | null = null;
		if (parent) {
			try {
				parentPayload = JSON.parse(parent.payload_json) as DiagnosticReportPayload;
			} catch {
				parentPayload = null;
			}
		}

		const hasBaseline = parentPayload !== null || followUp?.previousFindings !== undefined;
		const currentFindings = new Set(
			(payload.findings ?? []).filter((f) => !isSessionTransientFinding(f)),
		);
		const baseFindingsList = (parentPayload?.findings ?? followUp?.previousFindings ?? []).filter(
			(f) => !isSessionTransientFinding(f),
		);
		const baseFindings = new Set(baseFindingsList);

		const resolvedFindings = hasBaseline
			? Array.from(baseFindings).filter((f) => !currentFindings.has(f))
			: (followUp?.resolvedFindings ?? []).filter((f) => !isSessionTransientFinding(f));
		const persistingFindings = Array.from(baseFindings).filter((f) => currentFindings.has(f));
		const newFindings = hasBaseline
			? Array.from(currentFindings).filter((f) => !baseFindings.has(f))
			: [];

		const outcomeValue = row.follow_up_outcome || followUp?.outcome || "";
		const outcomeBadge =
			outcomeValue === "verified_fixed"
				? `<span class="badge badge-ok">用户反馈：已修复</span>`
				: outcomeValue === "still_reproducing"
					? `<span class="badge badge-warn">用户反馈：更新后仍有问题</span>`
					: "";

		const parentLinkHtml = parent
			? `<a class="mono" href="/admin/reports/${encodeURIComponent(parent.code)}"><strong>${escapeHtml(parent.code)}</strong></a>`
			: `<span class="mono"><strong>${escapeHtml(parentCode)}</strong></span> <span class="muted">（原报告已过期或不存在，以下基于脱敏摘要对比）</span>`;

		const beforeVersion = parent
			? `${parent.app_version} (${parent.build})`
			: followUp?.previousAppVersion || "未知旧版本";
		const afterVersion = `${row.app_version} (${row.build})`;

		const metricsHtml = parent
			? `<div class="grid" style="margin-top:10px;">
				<div><div class="kv-label">版本演进</div><div class="kv-val mono">${escapeHtml(beforeVersion)} → <strong>${escapeHtml(afterVersion)}</strong></div></div>
				<div><div class="kv-label">家庭配对变化</div><div class="kv-val">${parent.paired ? "已配对" : "未配对"} → <strong>${row.paired ? "已配对" : "未配对"}</strong></div></div>
				<div><div class="kv-label">离线设备数变化</div><div class="kv-val">${renderCountDelta(parent.offline_count, row.offline_count, " 台")}</div></div>
				<div><div class="kv-label">家庭感叹号失败项</div><div class="kv-val">${renderCountDelta(parent.failure_count, row.failure_count, " 项")}</div></div>
				<div><div class="kv-label">缺规格设备变化</div><div class="kv-val">${renderCountDelta(parent.missing_spec_count, row.missing_spec_count, " 台")}</div></div>
			</div>`
			: `<div class="grid" style="margin-top:10px;">
				<div><div class="kv-label">版本演进</div><div class="kv-val mono">${escapeHtml(beforeVersion)} → <strong>${escapeHtml(afterVersion)}</strong></div></div>
				<div><div class="kv-label">当前离线 / 感叹号 / 缺规格</div><div class="kv-val">${row.offline_count} 台离线 · ${row.failure_count} 项失败 · ${row.missing_spec_count} 台缺规格</div></div>
			</div>`;

		const findingsDiffParts: string[] = [];
		if (resolvedFindings.length > 0) {
			findingsDiffParts.push(
				`<div><span class="muted">已消除线索：</span>${resolvedFindings
					.map((f) => `<span class="badge badge-ok mono">✓ ${escapeHtml(f)}</span>`)
					.join(" ")}</div>`,
			);
		}
		if (persistingFindings.length > 0) {
			findingsDiffParts.push(
				`<div><span class="muted">持续存在线索：</span>${persistingFindings
					.map((f) => `<span class="badge badge-warn mono">⚠ ${escapeHtml(f)}</span>`)
					.join(" ")}</div>`,
			);
		}
		if (newFindings.length > 0) {
			findingsDiffParts.push(
				`<div><span class="muted">新出现线索：</span>${newFindings
					.map((f) => `<span class="badge badge-err mono">+ ${escapeHtml(f)}</span>`)
					.join(" ")}</div>`,
			);
		}
		const findingsDiffHtml =
			findingsDiffParts.length > 0
				? `<div style="margin-top:10px;display:flex;flex-direction:column;gap:6px;">${findingsDiffParts.join("")}</div>`
				: `<div class="muted" style="margin-top:10px;">前后两次快照均无异常线索差异。</div>`;

		sections.push(`<div class="card" style="border-color:var(--accent);">
			<div style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;margin-bottom:6px;">
				<h2 style="margin:0;">🔄 复检前后对比（关联原诊断码 ${parentLinkHtml}）</h2>
				<div class="toolbar">${outcomeBadge}</div>
			</div>
			${metricsHtml}
			${findingsDiffHtml}
		</div>`);
	}

	const children = related?.children ?? [];
	if (children.length > 0) {
		const childRows = children
			.map((c) => {
				const outcomeBadge =
					c.follow_up_outcome === "verified_fixed"
						? `<span class="badge badge-ok">用户确认已修复</span>`
						: c.follow_up_outcome === "still_reproducing"
							? `<span class="badge badge-warn">更新后仍有问题</span>`
							: `<span class="muted">—</span>`;
				return `<tr>
					<td class="mono"><a href="/admin/reports/${encodeURIComponent(c.code)}"><strong>${escapeHtml(c.code)}</strong></a></td>
					<td class="mono muted">${escapeHtml(c.day)}</td>
					<td class="mono">${escapeHtml(c.app_version)} (${escapeHtml(c.build)})</td>
					<td>${outcomeBadge}</td>
					<td>离线 ${renderCountDelta(row.offline_count, c.offline_count)} · 感叹号 ${renderCountDelta(row.failure_count, c.failure_count)}</td>
				</tr>`;
			})
			.join("\n");

		sections.push(`<div class="card">
			<h2>🔗 后续复检跟进记录（${children.length} 条）</h2>
			<table>
				<thead>
					<tr>
						<th>复检诊断码</th>
						<th>日期 (UTC)</th>
						<th>复检版本</th>
						<th>复检结论</th>
						<th>相对本报告指标变化</th>
					</tr>
				</thead>
				<tbody>${childRows}</tbody>
			</table>
		</div>`);
	}

	return sections.join("\n");
}

export function renderReportDetailPage(
	row: DiagnosticReportDetailRow,
	payload: DiagnosticReportPayload,
	related?: RelatedDiagnosticReports,
): string {
	const allFailures = payload.devices.flatMap((d) =>
		d.homeKitReadFailures.map((f) => ({ device: d, failure: f })),
	);

	const failuresSection =
		allFailures.length > 0
			? `<div class="card">
				<h2>HomeKit 读取失败项（家庭 App 感叹号来源 · ${allFailures.length} 项）</h2>
				<table>
					<thead>
						<tr><th>序号</th><th>型号</th><th>Service</th><th>Characteristic</th><th>Source</th><th>HAP Status</th></tr>
					</thead>
					<tbody>
						${allFailures
							.map(
								({ device, failure }) => `<tr>
									<td class="mono">${escapeHtml(device.id)}</td>
									<td class="mono"><strong>${escapeHtml(device.model)}</strong></td>
									<td class="mono">${escapeHtml(failure.service)}</td>
									<td class="mono">${escapeHtml(failure.characteristic)}</td>
									<td class="mono">${escapeHtml(failure.source)}</td>
									<td class="mono"><span class="badge badge-err">${failure.status}</span></td>
								</tr>`,
							)
							.join("\n")}
					</tbody>
				</table>
			</div>`
			: "";

	const missingSpecsSection =
		payload.devicesWithoutSpecs.length > 0
			? `<div class="card">
				<h2>缺少本地规格的设备（${payload.devicesWithoutSpecs.length} 台）</h2>
				<table>
					<thead>
						<tr><th>序号</th><th>型号</th><th>Spec URN</th><th>广播发现 / 探测</th></tr>
					</thead>
					<tbody>
						${payload.devicesWithoutSpecs
							.map(
								(d) => `<tr>
									<td class="mono">${escapeHtml(d.id)}</td>
									<td class="mono"><strong>${escapeHtml(d.model)}</strong></td>
									<td class="mono muted">${escapeHtml(d.specType || "—")}</td>
									<td class="mono muted">${
										d.discoveryMatched === undefined && !d.probeFailure
											? "—"
											: [
													d.discoveryMatched !== undefined
														? d.discoveryMatched
															? "广播可见"
															: "广播未见"
														: "",
													d.probeFailure ? `probe=${escapeHtml(d.probeFailure)}` : "",
												]
													.filter(Boolean)
													.join(" · ")
									}</td>
								</tr>`,
							)
							.join("\n")}
					</tbody>
				</table>
			</div>`
			: "";

	const findingsSection =
		payload.findings && payload.findings.length > 0
			? `<div class="card">
				<h2>自动诊断线索（${payload.findings.length} 项）</h2>
				<div class="toolbar">
					${payload.findings
						.map((f) => `<span class="badge badge-warn mono">${escapeHtml(f)}</span>`)
						.join(" ")}
				</div>
			</div>`
			: "";

	const envItems: string[] = [];
	if (payload.network) {
		const net = payload.network;
		envItems.push(
			`<div><div class="kv-label">本地 IPv4 / 代理隧道</div><div class="kv-val">${net.ipv4Interfaces} 个网卡 · ${
				net.utunActive
					? `<span class="badge badge-warn">TUN/VPN 开启</span>`
					: `<span class="badge badge-ok">无 VPN 隧道</span>`
			}${net.multipleDeviceSubnets ? ` · <span class="badge badge-warn">多网段设备</span>` : ""}${
				net.duplicateHostCount > 0
					? ` · <span class="badge badge-warn">重复 IP ×${net.duplicateHostCount}</span>`
					: ""
			}</div></div>`,
		);
	}
	if (payload.lanDiscovery) {
		const disc = payload.lanDiscovery;
		const discDetail =
			disc.outcome === "completed"
				? `回应 ${disc.respondingCount ?? 0} 台 · 匹配 ${disc.matchedCount ?? 0} 台${
						disc.addressChangedCount ? ` · 换 IP ${disc.addressChangedCount} 台` : ""
					}`
				: `${escapeHtml(disc.outcome)}${disc.failureKind ? ` (${escapeHtml(disc.failureKind)})` : ""}`;
		envItems.push(
			`<div><div class="kv-label">局域网 UDP 广播采样</div><div class="kv-val">${discDetail}</div></div>`,
		);
	}
	if (payload.homeKit) {
		const hk = payload.homeKit;
		const bonjourBadge =
			hk.bonjourSelfVisible === undefined
				? "未检测"
				: hk.bonjourSelfVisible
					? `<span class="badge badge-ok">Bonjour 可见</span>`
					: `<span class="badge badge-err">Bonjour 未见</span>`;
		envItems.push(
			`<div><div class="kv-label">HAP 传输与控制器</div><div class="kv-val">${bonjourBadge}${
				hk.controllerCount !== undefined ? ` · 控制器 ${hk.controllerCount}` : ""
			} · TCP ${hk.recentTCPConnections}${
				hk.failedRequests > 0 ? `（失败 ${hk.failedRequests}）` : ""
			}</div></div>`,
		);
	}
	const runtimeEnvSection =
		envItems.length > 0
			? `<div class="card">
				<h2>链路与网络环境摘要（零隐私）</h2>
				<div class="grid">${envItems.join("\n")}</div>
			</div>`
			: "";

	const skippedSection =
		payload.skippedDevices && payload.skippedDevices.length > 0
			? `<div class="card">
				<h2>云端导入已跳过的非局域网设备（${payload.skippedDevices.reduce((sum, s) => sum + s.count, 0)} 台）</h2>
				<table>
					<thead>
						<tr><th>型号</th><th>跳过原因</th><th>数量</th></tr>
					</thead>
					<tbody>
						${payload.skippedDevices
							.map(
								(s) => `<tr>
									<td class="mono"><strong>${escapeHtml(s.model)}</strong></td>
									<td class="mono"><span class="badge badge-info">${escapeHtml(s.reason)}</span></td>
									<td class="mono">${s.count}</td>
								</tr>`,
							)
							.join("\n")}
					</tbody>
				</table>
			</div>`
			: "";

	const devicesHtml =
		payload.devices.length === 0
			? `<div class="card muted">报告中没有已加载规格的设备快照。</div>`
			: payload.devices
					.map((d) => {
						const healthClass = d.health === "online" ? "badge-ok" : "badge-warn";
						const readingErrorCount = d.readings.filter(
							(r) => Boolean(r.error) || (r.code !== undefined && r.code !== 0),
						).length;
						const readingsRows =
							d.readings.length === 0
								? `<tr><td colspan="5" class="muted">无可读属性</td></tr>`
								: d.readings
										.map((r) => {
											const kindLabel =
												r.valueKind && r.valueKind !== "none"
													? `<span class="badge badge-ok">${escapeHtml(r.valueKind)}</span>`
													: `<span class="muted">none</span>`;
											const validationBadge = r.validationReason
												? ` <span class="badge badge-warn mono">${escapeHtml(r.validationReason)}</span>`
												: "";
											return `<tr>
												<td class="mono">${escapeHtml(r.id)}</td>
												<td>${escapeHtml(r.name || "—")}</td>
												<td class="mono">${kindLabel}</td>
												<td class="mono">${r.code !== undefined ? (r.code === 0 ? "0" : `<span class="badge badge-err">${r.code}</span>`) : "—"}</td>
												<td class="muted">${escapeHtml(r.error ?? "")}${validationBadge}</td>
											</tr>`;
										})
										.join("\n");

						const failedCommandCount = (d.recentCommands ?? []).filter(
							(c) => c.outcome === "failed",
						).length;
						const shouldOpen =
							d.homeKitReadFailures.length > 0 || readingErrorCount > 0 || failedCommandCount > 0;

						const lanBadges: string[] = [];
						if (d.protocol) {
							const accessClass = d.protocol.specAccess === "gattOnly" ? "badge-warn" : "";
							lanBadges.push(
								`<span class="badge ${accessClass} mono">spec:${escapeHtml(d.protocol.specAccess)}</span>`,
							);
							if (d.protocol.cloudPid !== undefined) {
								lanBadges.push(`<span class="badge mono">pid:${d.protocol.cloudPid}</span>`);
							}
							if (d.protocol.addedVia) {
								lanBadges.push(
									`<span class="badge mono">via:${escapeHtml(d.protocol.addedVia)}</span>`,
								);
							}
						}
						if (d.lan) {
							if (d.lan.readMethod) {
								lanBadges.push(`<span class="badge mono">${escapeHtml(d.lan.readMethod)}</span>`);
							}
							if (d.lan.firmware) {
								lanBadges.push(`<span class="badge mono">fw ${escapeHtml(d.lan.firmware)}</span>`);
							}
							if (d.lan.subnetRelation) {
								const subBadge =
									d.lan.subnetRelation === "sameSubnet"
										? `<span class="badge badge-ok">同子网</span>`
										: d.lan.subnetRelation === "differentSubnet"
											? `<span class="badge badge-err">跨子网</span>`
											: `<span class="badge badge-err">无本地 IPv4</span>`;
								lanBadges.push(subBadge);
							}
							if (d.lan.discoveryMatched !== undefined) {
								lanBadges.push(
									d.lan.discoveryMatched
										? `<span class="badge badge-ok">广播可见</span>`
										: `<span class="badge badge-warn">广播未见</span>`,
								);
							}
							if (d.lan.probeFailure) {
								lanBadges.push(
									`<span class="badge badge-err mono">probe: ${escapeHtml(d.lan.probeFailure)}</span>`,
								);
							}
							if (d.lan.reads !== undefined) {
								const failInfo =
									(d.lan.failures ?? 0) > 0
										? ` · 失败 ${d.lan.failures}（超时 ${d.lan.timeouts ?? 0}）`
										: "";
								lanBadges.push(
									`<span class="badge">读取 ${d.lan.reads} 次${escapeHtml(failInfo)}</span>`,
								);
							}
							if (d.lan.batchLimit !== undefined && d.lan.batchLimit < 15) {
								lanBadges.push(
									`<span class="badge badge-warn">分批上限 ${d.lan.batchLimit}</span>`,
								);
							}
							if (d.lan.suppressedProperties) {
								lanBadges.push(
									`<span class="badge badge-warn">压制属性 ${d.lan.suppressedProperties}</span>`,
								);
							}
							if (d.lan.backoffSeconds) {
								lanBadges.push(
									`<span class="badge badge-warn">读取退避 ${d.lan.backoffSeconds}s</span>`,
								);
							}
						}
						const lanHtml =
							lanBadges.length > 0
								? `<div class="toolbar" style="margin-bottom:8px;">${lanBadges.join(" ")}</div>`
								: "";

						const commandsHtml =
							d.recentCommands && d.recentCommands.length > 0
								? `<details${failedCommandCount > 0 ? " open" : ""} style="margin-bottom:8px;">
									<summary class="muted" style="cursor:pointer;">最近控制指令（${d.recentCommands.length} 条${failedCommandCount > 0 ? ` · ${failedCommandCount} 条失败` : ""} · 不含写入值）</summary>
									<table style="margin-top:6px;">
										<thead><tr><th>来源</th><th>属性 / 动作</th><th>结果</th><th>错误码</th></tr></thead>
										<tbody>
											${d.recentCommands
												.map((c) => {
													const outClass =
														c.outcome === "failed"
															? "badge-err"
															: c.outcome === "confirmed"
																? "badge-ok"
																: "badge-info";
													return `<tr>
														<td class="mono">${escapeHtml(c.source)}</td>
														<td class="mono">${escapeHtml(c.capability)}</td>
														<td><span class="badge ${outClass} mono">${escapeHtml(c.outcome)}</span></td>
														<td class="mono muted">${escapeHtml(c.errorCode ?? "—")}</td>
													</tr>`;
												})
												.join("\n")}
										</tbody>
									</table>
								</details>`
								: "";

						const homeHtml =
							d.home && d.home.services.length > 0
								? `<details style="margin-bottom:8px;">
									<summary class="muted" style="cursor:pointer;">HomeKit 服务映射拓扑（${d.home.services.length} 个服务${d.home.excludedCount ? ` · 已隐藏 ${d.home.excludedCount}` : ""}${d.home.omittedCount ? ` · 超限省略 ${d.home.omittedCount}` : ""}）</summary>
									<table style="margin-top:6px;">
										<thead><tr><th>HAP 服务</th><th>主服务</th><th>绑定属性源</th></tr></thead>
										<tbody>
											${d.home.services
												.map(
													(s) => `<tr>
														<td class="mono"><strong>${escapeHtml(s.type)}</strong></td>
														<td>${s.primary ? `<span class="badge badge-info">Primary</span>` : `<span class="muted">—</span>`}</td>
														<td class="mono muted">${escapeHtml(s.sources.join(", ") || "—")}</td>
													</tr>`,
												)
												.join("\n")}
										</tbody>
									</table>
								</details>`
								: "";

						const deviceFindingsHtml =
							d.findings && d.findings.length > 0
								? `<div class="toolbar" style="margin-bottom:8px;">${d.findings
										.map((f) => `<span class="badge badge-warn mono">${escapeHtml(f)}</span>`)
										.join(" ")}</div>`
								: "";
						const foldedReadingNote =
							d.readableCount !== undefined
								? `已展开 ${d.readings.length} / 共 ${d.readableCount} 项可读${
										d.unreadCount ? ` · 未读空项 ${d.unreadCount}` : ""
									}`
								: `${d.readings.length} 项`;

						return `<div class="card">
							<div style="display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px;margin-bottom:8px;">
								<div>
									<strong class="mono">${escapeHtml(d.model)}</strong>
									<span class="mono muted"> · ${escapeHtml(d.id)}</span>
								</div>
								<div class="toolbar">
									<span class="badge ${healthClass}">${escapeHtml(d.health)}</span>
									<span class="badge">${d.homeKitSupported ? (d.homeIncluded ? "已加入家庭" : "家庭已隐藏") : "无家庭映射"}</span>
									${d.offlineReadFailureCount ? `<span class="badge badge-warn">离线折叠 ${d.offlineReadFailureCount} 项 -70402</span>` : ""}
									${failedCommandCount > 0 ? `<span class="badge badge-err">${failedCommandCount} 条控制失败</span>` : ""}
									${readingErrorCount > 0 ? `<span class="badge badge-err">${readingErrorCount} 项属性异常</span>` : ""}
									${d.retryFailures ? `<span class="badge badge-warn">重试失败 ${d.retryFailures} 次</span>` : ""}
								</div>
							</div>
							<div class="muted mono" style="margin-bottom:6px;">Spec: ${escapeHtml(d.specType ?? "—")}</div>
							${deviceFindingsHtml}
							${lanHtml}
							${d.lastError ? `<div class="badge badge-err" style="margin-bottom:8px;">最近错误：${escapeHtml(d.lastError)}</div>` : ""}
							${commandsHtml}
							${homeHtml}
							<details${shouldOpen ? " open" : ""}>
								<summary class="muted" style="cursor:pointer;">查看属性读取状态（${foldedReadingNote} · 不采集具体数值）</summary>
								<table style="margin-top:6px;">
									<thead><tr><th>ID</th><th>Spec 属性</th><th>读取类型</th><th>状态码</th><th>错误说明</th></tr></thead>
									<tbody>${readingsRows}</tbody>
								</table>
							</details>
						</div>`;
					})
					.join("\n");

	const feedbackCategory = row.feedback_category || payload.feedback?.category || "";
	const feedbackMessage = row.feedback_message || payload.feedback?.message || "";
	const feedbackSection =
		feedbackCategory || feedbackMessage
			? `<div class="card" style="border-color:var(--accent);">
				<div style="display:flex;flex-wrap:wrap;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px;">
					<h2 style="margin:0;">💬 用户问题反馈</h2>
					<span class="badge badge-info">${escapeHtml(formatFeedbackCategory(feedbackCategory))}</span>
				</div>
				${
					feedbackMessage
						? `<div style="white-space:pre-wrap;word-break:break-word;font-size:14px;line-height:1.6;">${escapeHtml(feedbackMessage)}</div>`
						: `<div class="muted">用户仅选择了问题分类，未填写补充文字。</div>`
				}
			</div>`
			: "";

	const followUpSection = renderFollowUpAndDiffSection(row, payload, related);
	const prettyJson = JSON.stringify(payload, null, 2);

	return layout(
		row.code,
		`<div class="header">
			<div>
				<div class="muted"><a href="/admin">← 返回诊断列表</a></div>
				<div class="toolbar" style="margin-top:4px;">
					<h1 class="mono">${escapeHtml(row.code)}</h1>
				</div>
			</div>
			<div class="toolbar">
				<a class="btn secondary" href="/admin/reports/${encodeURIComponent(row.code)}/raw.json">下载 JSON</a>
				<form method="post" action="/admin/reports/${encodeURIComponent(row.code)}/delete">
					<button type="submit" class="danger">删除此报告</button>
				</form>
			</div>
		</div>

		${feedbackSection}
		${followUpSection}

		<div class="card">
			<div class="grid">
				<div><div class="kv-label">App 版本</div><div class="kv-val">${escapeHtml(row.app_version)} (${escapeHtml(row.build)})</div></div>
				<div><div class="kv-label">系统平台</div><div class="kv-val">${escapeHtml(formatOsLabel(row.macos))}</div></div>
				<div><div class="kv-label">桥接状态</div><div class="kv-val">${escapeHtml(row.bridge_status)} · ${row.paired ? "已配对" : "未配对"}（${row.accessories} 个配件）</div></div>
				<div><div class="kv-label">保持唤醒</div><div class="kv-val">${payload.keepsMacAwake ? "开启" : "关闭"}</div></div>
				<div><div class="kv-label">接收日期 (UTC)</div><div class="kv-val mono">${escapeHtml(row.day)}</div></div>
				<div><div class="kv-label">到期销毁日期 (UTC)</div><div class="kv-val mono">${escapeHtml(row.expires_at.slice(0, 10))}</div></div>
			</div>
		</div>

		${runtimeEnvSection}
		${findingsSection}
		${skippedSection}
		${failuresSection}
		${missingSpecsSection}
		${devicesHtml}

		<div class="card">
			<details>
				<summary style="cursor:pointer;font-weight:600;">查看完整原始 JSON</summary>
				<pre class="mono">${escapeHtml(prettyJson)}</pre>
			</details>
		</div>`,
	);
}
