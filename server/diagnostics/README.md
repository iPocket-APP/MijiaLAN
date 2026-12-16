# MijiaLAN Diagnostics Worker

基于 **Cloudflare Workers + D1 + Rate Limiting + Cron Triggers** 的纯手动诊断接收服务。

- **零自动搜集（单向匿名收件箱）**：没有后台遥测接口，也没有状态轮询接口；更新后的修复验证完全在客户端本地完成，仅在用户主动点击 **「? 遇到问题？」** 或 **「设置 → 诊断」** 中的发送按钮时单向接收一次白名单快照。
- **隐私多层防线**：
  - 不存储、不打印请求方 `CF-Connecting-IP`（仅在边缘内存限流器瞬时计数：上传 1 次/分钟/IP）。
  - 拒绝未知 JSON 字段，拒绝真实米家 `did`（客户端已替换为单次报告内的 `device-1`, `device-2` 匿名序号）。
  - 服务端二次正则扫描，拒绝任何夹带 32 位十六进制 Token、IPv4/IPv6 地址、MAC 地址或 `X-HM://` 配对码的结构化载荷；对用户手填的 `feedback.message` 执行双重自动掩码脱敏（IP、MAC、Token、配对码、邮箱及连续 8 位以上数字均自动替换为占位符）。
  - **可选无状态复检关联（`parentCode`）**：当用户在更新版本后本地复检发现问题仍在并主动勾选关联原诊断码时，报告可附带原 `MJ-XXXX-XXXX` 诊断码与脱敏 `findings` 摘要，无需签发任何鉴权 Token。
  - 默认保留 **30 天**，由每日 Cron Trigger (`0 3 * * *`) 自动物理删除过期记录。
- **管理查看台**：内置零外部依赖、零内联脚本（`script-src 'none'`）的服务端渲染管理台 `/admin`（支持 `?feedback=1` 筛选问题反馈、`?followup=1` 筛选复检跟进，以及更新前后的指标与 `findings` 差异对比）与 Bearer JSON API `/admin/api/reports`。

## 本地开发与测试

```bash
cd server/diagnostics

# 1. 配置本地管理密钥（至少 24 位随机字符）
cp .dev.vars.example .dev.vars

# 2. 初始化本地模拟 D1 表结构
npx cf d1 migrations apply mijialan-diagnostics --local --dir ./migrations

# 3. 运行类型检查与测试套件
npm run typecheck
npm test

# 4. 启动本地开发服务
npm run dev -- --port 8787
```

客户端本地联调可指定临时端点：

```bash
MIJIALAN_DIAGNOSTICS_ENDPOINT="http://127.0.0.1:8787/api/v1/diagnostics" open /Applications/MijiaLAN.app
```

## 部署到 Cloudflare

```bash
cd server/diagnostics

# 1. 登录 Cloudflare CLI（首次）
npx cf auth login

# 2. 执行远程 D1 表结构迁移（D1 ID 已绑定在 cloudflare.config.ts）
npx cf d1 migrations apply 42044362-0b65-4383-b436-4681321ad462 --dir ./migrations

# 3. 部署 Worker（默认生产绑定 diagnostics.ipocket.xyz，并从本地忽略文件 .dev.vars 同步 ADMIN_TOKEN）
npx cf deploy --secrets-file .dev.vars
```

部署完成后：

- 客户端默认上报地址：`https://diagnostics.ipocket.xyz/api/v1/diagnostics`（也可在打包客户端时通过 `MIJIALAN_DIAGNOSTICS_ENDPOINT="https://..." ./scripts/build_app.sh release` 覆盖）。
- 开发者管理台：`https://diagnostics.ipocket.xyz/admin`（也可叠加 Cloudflare Access Zero Trust 保护 `/admin*`）。
