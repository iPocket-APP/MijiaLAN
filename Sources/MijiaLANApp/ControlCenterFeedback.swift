import AppKit
import MijiaCore
import MijiaLAN
import MijiaSupport
import SwiftUI

/// In-panel issue reporting view opened from the top-bar `?` button.
/// Sends the user's selected category and problem description together with the zero-privacy diagnostic snapshot.
struct ControlCenterFeedback: View {
    @ObservedObject var model: AppModel
    @ObservedObject var draft: PanelFeedbackDraft
    var openImport: (() -> Void)? = nil
    @Environment(\.colorScheme) private var scheme
    @Environment(\.panelPresented) private var panelPresented
    @State private var editorFocused = false
    @State private var copiedCode: String?

    private static let topRowCategories: [DiagnosticReport.FeedbackCategory] = [.pairing, .offline, .control]
    private static let bottomRowCategories: [DiagnosticReport.FeedbackCategory] = [.status, .other]

    private var maxCharacters: Int { DiagnosticReport.Feedback.maxMessageCharacters }

    var body: some View {
        let palette = ControlCenterPalette(scheme: scheme)
        let charCount = min(draft.message.count, maxCharacters)
        VStack(alignment: .leading, spacing: 12) {
            Text(L10n.tr(
                "选择问题类型或简要描述现象，点击发送后会将匿名设备诊断一并传回诊断台。",
                "Pick an issue type or describe what happened. Sending attaches an anonymous technical snapshot."
            ))
            .font(.system(size: 12))
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)

            followUpBannerSection(palette: palette)

            localSelfCheckSection(palette: palette)

            VStack(alignment: .leading, spacing: 7) {
                Text(L10n.tr("问题类型", "Issue Type"))
                    .font(.system(size: 12, weight: .semibold))
                    .padding(.leading, 2)

                VStack(alignment: .leading, spacing: 6) {
                    HStack(spacing: 6) {
                        ForEach(Self.topRowCategories, id: \.self) { category in
                            FeedbackCategoryChip(
                                category: category,
                                isSelected: draft.category == category,
                                palette: palette
                            ) {
                                toggleCategory(category)
                            }
                        }
                    }
                    HStack(spacing: 6) {
                        ForEach(Self.bottomRowCategories, id: \.self) { category in
                            FeedbackCategoryChip(
                                category: category,
                                isSelected: draft.category == category,
                                palette: palette
                            ) {
                                toggleCategory(category)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                }
            }

            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(L10n.tr("问题描述", "Description"))
                        .font(.system(size: 12, weight: .semibold))
                        .padding(.leading, 2)
                    Spacer()
                    Text("\(charCount)/\(maxCharacters)")
                        .font(.system(size: 11).monospacedDigit())
                        .foregroundStyle(charCount >= maxCharacters - 30 ? .orange : .secondary)
                }

                ZStack(alignment: .topLeading) {
                    FeedbackTextEditor(
                        text: $draft.message,
                        isFocused: $editorFocused,
                        maxCharacters: maxCharacters,
                        isPresented: panelPresented,
                        accessibilityTitle: L10n.tr("问题描述", "Problem Description")
                    )
                    .frame(height: 104)

                    if draft.message.isEmpty {
                        Text(Self.placeholder(for: draft.category))
                        .font(.system(size: 12.5))
                        .foregroundStyle(.tertiary)
                        .padding(.horizontal, 11)
                        .padding(.vertical, 7)
                        .allowsHitTesting(false)
                    }
                }
                .background(palette.subtle, in: .rect(cornerRadius: 10))
                .overlay {
                    RoundedRectangle(cornerRadius: 10)
                        .strokeBorder(
                            editorFocused ? Color.accentColor.opacity(0.65) : Color.primary.opacity(0.09),
                            lineWidth: editorFocused ? 1.2 : 0.6
                        )
                }
            }

            if model.savedDiagnosticRecord == nil {
                manualFollowUpCodeSection(palette: palette)
            }

            statusView(palette: palette)

            if model.diagnosticsUploadCooldownUntil != nil {
                TimelineView(PanelTimelineSchedule(interval: 1, isActive: panelPresented)) { context in
                    submitButton(cooldownRemaining: model.remainingDiagnosticsCooldownSeconds(at: context.date))
                }
            } else {
                submitButton(cooldownRemaining: 0)
            }

            HStack(alignment: .top, spacing: 6) {
                Image(systemName: "lock.shield")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .padding(.top, 1)
                    .accessibilityHidden(true)
                Text(L10n.tr(
                    "零隐私保护：仅附带公开设备型号与错误状态，不含自定义名称、实时读数、IP、token 或个人信息。",
                    "Zero-privacy report: includes only public device models and error codes—no custom names, live readings, IPs, tokens, or personal info."
                ))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 6)
        .padding(.bottom, 16)
        .onValueChange(of: model.feedbackUpload) { state in
            if case .sent = state {
                editorFocused = false
                draft.clear()
            }
        }
        .onValueChange(of: model.diagnosticFollowUpActivity) { activity in
            if case .verified(let check) = activity {
                switch check.verdict {
                case .issuesPersist:
                    draft.linkSavedReport = true
                case .looksResolved:
                    draft.linkSavedReport = false
                case .improved, .noTechnicalAnomalyRecorded:
                    break
                }
            }
        }
        .onValueChange(of: draft.message) { newValue in
            if !newValue.isEmpty {
                model.clearFeedbackUploadReceipt()
            }
        }
    }

    private func toggleCategory(_ category: DiagnosticReport.FeedbackCategory) {
        model.clearFeedbackUploadReceipt()
        if draft.category == category {
            draft.category = nil
        } else {
            draft.category = category
        }
    }

    static func placeholder(for category: DiagnosticReport.FeedbackCategory?) -> String {
        switch category {
        case .pairing:
            L10n.tr(
                "可选：iPhone「家庭」扫码后提示什么（如找不到配件/无法添加）？家里有 HomePod 或 Apple TV 吗？\n请勿填写密码、手机号等个人信息。",
                "Optional: What did Home show after scanning (e.g. accessory not found / unable to add)? Do you have a HomePod or Apple TV?\nDo not include passwords, phone numbers, or personal info."
            )
        case .offline:
            L10n.tr(
                "可选：哪类设备显示离线？它在手机「米家」里能正常控制吗？Mac 和设备连在同一个路由器下吗？\n请勿填写密码、手机号等个人信息。",
                "Optional: Which device is offline? Does it work in the Xiaomi Home app, and is your Mac on the same router?\nDo not include passwords, phone numbers, or personal info."
            )
        case .control:
            L10n.tr(
                "可选：在 Mac 面板还是苹果「家庭」里操作哪个开关/滑块没有反应？\n请勿填写密码、手机号等个人信息。",
                "Optional: Which control failed to respond, and was it in the Mac panel or Apple Home?\nDo not include passwords, phone numbers, or personal info."
            )
        case .status:
            L10n.tr(
                "可选：哪项状态或挡位与设备实际情况不一致（例如已关闭仍显示开启、在「家庭」显示感叹号）？\n请勿填写密码、手机号等个人信息。",
                "Optional: Which state or reading differs from the real device (e.g. shows On while off, or has an alert in Home)?\nDo not include passwords, phone numbers, or personal info."
            )
        case .other:
            L10n.tr(
                "可选：请简要描述遇到的问题或复现步骤。\n请勿填写密码、手机号等个人信息。",
                "Optional: Briefly describe the issue or steps to reproduce.\nDo not include passwords, phone numbers, or personal info."
            )
        case nil:
            L10n.tr(
                "例如：哪台设备在「家庭」里显示感叹号，或扫码配对时提示什么。\n请勿填写密码、手机号等个人信息。",
                "e.g. Which accessory shows an alert in Home, or what message appeared during pairing.\nPlease do not include passwords, phone numbers, or personal info."
            )
        }
    }

    @ViewBuilder
    private func localSelfCheckSection(palette: ControlCenterPalette) -> some View {
        let hints = DiagnosticReport.localEnvironmentHints(model: model)
        if !hints.isEmpty {
            VStack(alignment: .leading, spacing: 7) {
                ForEach(hints) { hint in
                    VStack(alignment: .leading, spacing: 4) {
                        HStack(alignment: .firstTextBaseline, spacing: 6) {
                            Image(systemName: hint.symbol)
                                .font(.system(size: 11))
                                .foregroundStyle(hint.isSelfServiceActionable ? Color.orange : Color.accentColor)
                            Text(hint.title)
                                .font(.system(size: 11.5, weight: .semibold))
                            Spacer(minLength: 4)
                            switch hint.kind {
                            case .tokenRejected:
                                if let openImport {
                                    Button(L10n.tr("去重新导入", "Re-import")) {
                                        openImport()
                                    }
                                    .controlSize(.mini)
                                }
                            case .networkIsolation, .lanDiscoveryBlocked:
                                Button(L10n.tr("重新扫描", "Rescan")) {
                                    model.rediscoverNow()
                                }
                                .controlSize(.mini)
                                .disabled(model.isRediscovering)
                            case .protocolAdaptationNeeded, .noBridgeableHomeKitDevices:
                                EmptyView()
                            }
                        }
                        Text(hint.detail)
                            .font(.system(size: 10.5))
                            .foregroundStyle(.secondary)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(9)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(palette.subtle, in: .rect(cornerRadius: 9))
                    .overlay {
                        RoundedRectangle(cornerRadius: 9)
                            .strokeBorder(
                                (hint.isSelfServiceActionable ? Color.orange : Color.accentColor).opacity(0.28),
                                lineWidth: 0.7
                            )
                    }
                }
            }
        }
    }

    @ViewBuilder
    private func followUpBannerSection(palette: ControlCenterPalette) -> some View {
        if let record = model.savedDiagnosticRecord {
            savedFollowUpCard(record: record, palette: palette)
        } else if case .confirmedResolved(let resolvedCode) = model.diagnosticFollowUpActivity {
            HStack(spacing: 6) {
                Image(systemName: "checkmark.circle.fill")
                    .foregroundStyle(.green)
                    .font(.system(size: 12))
                Text(L10n.tr(
                    "已标记 \(resolvedCode) 解决，并已清除本机复检基线。",
                    "Marked \(resolvedCode) resolved and cleared the local baseline."
                ))
                .font(.system(size: 11.5))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
            .padding(9)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.subtle, in: .rect(cornerRadius: 10))
        }
    }

    @ViewBuilder
    private func savedFollowUpCard(
        record: DiagnosticReport.SavedRecord,
        palette: ControlCenterPalette
    ) -> some View {
        let updated = model.hasUpdatedSinceSavedDiagnostic
        let currentVer = model.currentAppVersionPair.version
        VStack(alignment: .leading, spacing: 8) {
            HStack(alignment: .top, spacing: 7) {
                Image(systemName: updated ? "arrow.triangle.2.circlepath.circle.fill" : "stethoscope")
                    .font(.system(size: 13))
                    .foregroundStyle(updated ? Color.accentColor : .secondary)
                    .padding(.top, 1)

                VStack(alignment: .leading, spacing: 2) {
                    HStack(spacing: 5) {
                        Text(updated ? L10n.tr("更新后复检", "Post-Update Check") : L10n.tr("上次诊断", "Previous Report"))
                            .font(.system(size: 11.5, weight: .semibold))
                        Text(record.code)
                            .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                            .textSelection(.enabled)
                    }
                    Text(savedRecordSubtitle(record: record, updated: updated, currentVersion: currentVer))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }

                Spacer(minLength: 4)

                HStack(spacing: 4) {
                    Button(copiedCode == record.code ? L10n.tr("已复制", "Copied") : L10n.tr("复制", "Copy")) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(record.code, forType: .string)
                        copiedCode = record.code
                    }
                    .controlSize(.mini)

                    Button {
                        draft.linkSavedReport = false
                        model.dismissSavedDiagnosticRecord()
                    } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 10, weight: .semibold))
                            .foregroundStyle(.secondary)
                            .frame(width: 18, height: 18)
                    }
                    .buttonStyle(.plain)
                    .help(L10n.tr("清除本机诊断记录", "Clear local diagnostic record"))
                    .accessibilityLabel(L10n.tr("清除本机诊断记录", "Clear local diagnostic record"))
                }
            }

            followUpActivityView

            HStack(spacing: 6) {
                Button(L10n.tr("本地复检", "Local Check")) {
                    model.verifySavedDiagnosticFix()
                }
                .controlSize(.small)
                .disabled(model.isBusyWithDiagnostics)

                Button(L10n.tr("已解决 · 清除", "Resolved · Clear")) {
                    draft.linkSavedReport = false
                    model.confirmSavedDiagnosticResolved()
                }
                .controlSize(.small)
                .disabled(model.isBusyWithDiagnostics)
            }

            Button {
                draft.linkSavedReport.toggle()
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: draft.linkSavedReport ? "checkmark.square.fill" : "square")
                        .font(.system(size: 11.5))
                        .foregroundStyle(draft.linkSavedReport ? Color.accentColor : .secondary)
                    Text(L10n.tr(
                        "仍有问题 · 本次发送关联 \(record.code)",
                        "Issue persists · Link \(record.code) when sending"
                    ))
                    .font(.system(size: 11))
                    .foregroundStyle(draft.linkSavedReport ? .primary : .secondary)
                }
            }
            .buttonStyle(.plain)
        }
        .padding(10)
        .background(palette.subtle, in: .rect(cornerRadius: 10))
        .overlay {
            RoundedRectangle(cornerRadius: 10)
                .strokeBorder(
                    updated ? Color.accentColor.opacity(0.45) : Color.primary.opacity(0.09),
                    lineWidth: updated ? 0.9 : 0.6
                )
        }
    }

    private func savedRecordSubtitle(
        record: DiagnosticReport.SavedRecord,
        updated: Bool,
        currentVersion: String
    ) -> String {
        var parts: [String] = []
        if updated, !record.appVersion.isEmpty, !currentVersion.isEmpty {
            parts.append(L10n.tr("v\(record.appVersion) → v\(currentVersion)", "v\(record.appVersion) → v\(currentVersion)"))
        } else if !record.appVersion.isEmpty {
            parts.append("v\(record.appVersion)")
        }
        if let cat = record.category {
            parts.append(cat.title)
        }
        return parts.isEmpty
            ? L10n.tr("可本地复检之前记录的异常是否已恢复", "Check whether previously recorded issues have cleared")
            : parts.joined(separator: " · ")
    }

    @ViewBuilder
    private var followUpActivityView: some View {
        switch model.diagnosticFollowUpActivity {
        case .idle, .confirmedResolved:
            EmptyView()
        case .verifyingLocalFix:
            HStack(spacing: 6) {
                ProgressView().controlSize(.small)
                Text(L10n.tr("正在本机实时探测设备与家庭桥状态…", "Checking local devices & Home bridge…"))
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
            }
        case .verified(let check):
            let symbol: String = switch check.verdict {
            case .looksResolved: "checkmark.circle.fill"
            case .improved: "sparkles"
            case .issuesPersist: "exclamationmark.triangle.fill"
            case .noTechnicalAnomalyRecorded: "info.circle.fill"
            }
            let tint: Color = switch check.verdict {
            case .looksResolved: .green
            case .improved: Color.accentColor
            case .issuesPersist: .orange
            case .noTechnicalAnomalyRecorded: .secondary
            }
            HStack(alignment: .top, spacing: 6) {
                Image(systemName: symbol)
                    .font(.system(size: 11.5))
                    .foregroundStyle(tint)
                    .padding(.top, 1)
                Text(check.summaryText)
                    .font(.system(size: 11))
                    .foregroundStyle(.primary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        case .failed(let message):
            HStack(alignment: .firstTextBaseline, spacing: 5) {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.system(size: 11))
                    .foregroundStyle(.orange)
                Text(message)
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder
    private func manualFollowUpCodeSection(palette: ControlCenterPalette) -> some View {
        if draft.showsManualCodeField {
            VStack(alignment: .leading, spacing: 4) {
                HStack(spacing: 6) {
                    Text(L10n.tr("关联旧诊断码", "Previous Code"))
                        .font(.system(size: 11.5, weight: .medium))
                        .foregroundStyle(.secondary)
                    TextField("MJ-XXXX-XXXX", text: $draft.manualParentCode)
                        .textFieldStyle(.roundedBorder)
                        .font(.system(size: 11.5, design: .monospaced))
                    Button(L10n.tr("取消", "Cancel")) {
                        draft.manualParentCode = ""
                        draft.showsManualCodeField = false
                    }
                    .buttonStyle(.link)
                    .font(.system(size: 11))
                }
                if !draft.trimmedManualCode.isEmpty, !draft.isManualCodeValid {
                    Text(L10n.tr("请输入形如 MJ-XXXX-XXXX 的 8 位诊断码。", "Enter a valid code formatted as MJ-XXXX-XXXX."))
                        .font(.system(size: 10.5))
                        .foregroundStyle(.orange)
                }
            }
        } else {
            Button {
                draft.showsManualCodeField = true
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "arrow.triangle.2.circlepath")
                        .font(.system(size: 10.5))
                    Text(L10n.tr("更新后问题仍在？关联之前的诊断码…", "Issue persists after updating? Link a previous code…"))
                        .font(.system(size: 11))
                }
            }
            .buttonStyle(.link)
        }
    }

    @ViewBuilder
    private func submitButton(cooldownRemaining: Int) -> some View {
        let onCooldown = cooldownRemaining > 0
        let activeParentCode = draft.activeFollowUpCode(savedCode: model.savedDiagnosticRecord?.code)
        let normalizedParent = activeParentCode.flatMap(DiagnosticReport.normalizeReportCode)
        let canSend = (draft.hasContent || normalizedParent != nil)
            && draft.isManualCodeValid
            && !model.isBusyWithDiagnostics
            && !onCooldown

        Button {
            copiedCode = nil
            editorFocused = false
            NSApp.keyWindow?.makeFirstResponder(nil)
            model.sendIssueFeedback(
                draft.buildFeedback(),
                followUpParentCode: activeParentCode
            )
        } label: {
            Group {
                if model.feedbackUpload == .sending {
                    HStack(spacing: 6) {
                        ProgressView().controlSize(.small)
                        Text(L10n.tr("正在读取诊断并发送…", "Reading diagnostics & sending…"))
                    }
                } else if onCooldown {
                    Text(L10n.tr("请等待 \(cooldownRemaining) 秒后再发送", "Wait \(cooldownRemaining)s to Send Again"))
                        .monospacedDigit()
                } else if let linked = normalizedParent {
                    Label(
                        L10n.tr("发送复检与诊断（关联 \(linked)）", "Send Follow-up (\(linked))"),
                        systemImage: "arrow.triangle.2.circlepath"
                    )
                } else {
                    Label(L10n.tr("发送反馈与诊断", "Send Feedback & Diagnostics"), systemImage: "paperplane.fill")
                }
            }
            .font(.system(size: 13, weight: .medium))
            .frame(maxWidth: .infinity)
            .padding(.vertical, 3)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.regular)
        .disabled(!canSend)
    }

    @ViewBuilder
    private func statusView(palette: ControlCenterPalette) -> some View {
        switch model.feedbackUpload {
        case .idle, .sending:
            EmptyView()
        case .sent(let receipt):
            VStack(alignment: .leading, spacing: 6) {
                HStack(spacing: 8) {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundStyle(.green)
                        .font(.system(size: 14))
                    VStack(alignment: .leading, spacing: 2) {
                        Text(L10n.tr("已发送至诊断后台", "Sent to Diagnostics"))
                            .font(.system(size: 12, weight: .semibold))
                        HStack(spacing: 4) {
                            Text(L10n.tr("诊断码", "Code"))
                                .font(.system(size: 11))
                                .foregroundStyle(.secondary)
                            Text(receipt.code)
                                .font(.system(size: 11.5, weight: .semibold, design: .monospaced))
                                .textSelection(.enabled)
                        }
                    }
                    Spacer(minLength: 4)
                    Button(copiedCode == receipt.code ? L10n.tr("已复制", "Copied") : L10n.tr("复制诊断码", "Copy Code")) {
                        NSPasteboard.general.clearContents()
                        NSPasteboard.general.setString(receipt.code, forType: .string)
                        copiedCode = receipt.code
                    }
                    .controlSize(.small)
                }
                if let parent = receipt.parentCode {
                    Text(L10n.tr("已关联原诊断码 \(parent)，便于对比更新前后状态。",
                                 "Linked to previous code \(parent) for before/after comparison."))
                        .font(.system(size: 11))
                        .foregroundStyle(.secondary)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Text(L10n.tr(
                    "本机已记录异常基线，更新后续版本后可回到此处点击「本地复检」验证；如需联系开发者，请在 GitHub Issue 中附上该诊断码。",
                    "A local baseline was saved so you can run Local Check after updating. Include this code in a GitHub Issue if you contact the developer."
                ))
                .font(.system(size: 11))
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            }
            .padding(10)
            .background(palette.subtle, in: .rect(cornerRadius: 10))
            .overlay {
                RoundedRectangle(cornerRadius: 10)
                    .strokeBorder(Color.green.opacity(0.35), lineWidth: 0.8)
            }
        case .failed(let message):
            HStack(alignment: .firstTextBaseline, spacing: 6) {
                Image(systemName: "exclamationmark.circle.fill")
                    .foregroundStyle(.orange)
                    .font(.system(size: 12))
                Text(L10n.tr("发送失败：\(message)", "Could not send: \(message)"))
                    .font(.system(size: 11.5))
                    .foregroundStyle(.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }
}

/// Layer-backed, zero-background AppKit text editor that never flashes a white `NSTextView` background
/// or steals first-responder focus mid-transition when pushed into the menu-bar panel.
private struct FeedbackTextEditor: NSViewRepresentable {
    @Binding var text: String
    @Binding var isFocused: Bool
    let maxCharacters: Int
    let isPresented: Bool
    let accessibilityTitle: String

    func makeCoordinator() -> Coordinator {
        Coordinator(text: $text, isFocused: $isFocused, maxCharacters: maxCharacters)
    }

    func makeNSView(context: Context) -> NSScrollView {
        let scrollView = NSScrollView()
        scrollView.wantsLayer = true
        scrollView.drawsBackground = false
        scrollView.borderType = .noBorder
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.scrollerStyle = .overlay
        scrollView.contentView.wantsLayer = true
        scrollView.contentView.drawsBackground = false

        let textView = FeedbackNSTextView()
        textView.wantsLayer = true
        textView.drawsBackground = false
        textView.backgroundColor = .clear
        textView.isRichText = false
        textView.importsGraphics = false
        textView.allowsUndo = true
        textView.isEditable = true
        textView.isSelectable = true
        textView.font = .systemFont(ofSize: 12.5)
        textView.textColor = .labelColor
        textView.insertionPointColor = .controlAccentColor
        textView.textContainerInset = NSSize(width: 7, height: 7)
        textView.textContainer?.lineFragmentPadding = 4
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        textView.textContainer?.widthTracksTextView = true
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.isAutomaticTextReplacementEnabled = false
        textView.setAccessibilityLabel(accessibilityTitle)
        textView.string = text
        textView.delegate = context.coordinator
        textView.onFocusChanged = { [weak coordinator = context.coordinator] focused in
            coordinator?.reportFocus(focused)
        }

        scrollView.documentView = textView
        context.coordinator.textView = textView
        if isPresented {
            context.coordinator.armKeyboardFocusAfterTransition()
        }
        return scrollView
    }

    func updateNSView(_ scrollView: NSScrollView, context: Context) {
        context.coordinator.textBinding = $text
        context.coordinator.focusBinding = $isFocused
        context.coordinator.maxCharacters = maxCharacters
        guard let textView = context.coordinator.textView else { return }
        if !textView.hasMarkedText(), textView.string != text {
            textView.string = text
        }
        if !isFocused, textView.window?.firstResponder === textView {
            textView.window?.makeFirstResponder(nil)
        }
    }

    static func dismantleNSView(_ scrollView: NSScrollView, coordinator: Coordinator) {
        coordinator.teardown()
    }

    @MainActor
    final class Coordinator: NSObject, NSTextViewDelegate {
        var textBinding: Binding<String>
        var focusBinding: Binding<Bool>
        var maxCharacters: Int
        weak var textView: FeedbackNSTextView?
        private var settleTask: Task<Void, Never>?

        init(text: Binding<String>, isFocused: Binding<Bool>, maxCharacters: Int) {
            self.textBinding = text
            self.focusBinding = isFocused
            self.maxCharacters = maxCharacters
        }

        func armKeyboardFocusAfterTransition() {
            settleTask?.cancel()
            settleTask = Task { @MainActor [weak self] in
                try? await MonotonicClock.sleep(for: .milliseconds(Int(PanelMotion.duration * 1000) + 40))
                guard !Task.isCancelled, let self, let textView = self.textView else { return }
                textView.allowsProgrammaticFocus = true
            }
        }

        func teardown() {
            settleTask?.cancel()
            settleTask = nil
        }

        func textDidChange(_ notification: Notification) {
            guard let textView else { return }
            guard !textView.hasMarkedText() else { return }
            var current = textView.string
            if current.count > maxCharacters {
                current = String(current.prefix(maxCharacters))
                textView.string = current
            }
            if textBinding.wrappedValue != current {
                textBinding.wrappedValue = current
            }
        }

        func reportFocus(_ focused: Bool) {
            if focusBinding.wrappedValue != focused {
                focusBinding.wrappedValue = focused
            }
        }
    }
}

private final class FeedbackNSTextView: NSTextView {
    /// Blocks AppKit's automatic key-view loop from stealing first responder on frame 1 of the slide-in transition,
    /// while still allowing immediate focus whenever the user explicitly clicks inside the editor.
    var allowsProgrammaticFocus = false
    var onFocusChanged: ((Bool) -> Void)?

    override var acceptsFirstResponder: Bool {
        allowsProgrammaticFocus
    }

    override func mouseDown(with event: NSEvent) {
        allowsProgrammaticFocus = true
        window?.makeFirstResponder(self)
        super.mouseDown(with: event)
    }

    override func becomeFirstResponder() -> Bool {
        let accepted = super.becomeFirstResponder()
        if accepted { onFocusChanged?(true) }
        return accepted
    }

    override func resignFirstResponder() -> Bool {
        let resigned = super.resignFirstResponder()
        if resigned { onFocusChanged?(false) }
        return resigned
    }

    override func performKeyEquivalent(with event: NSEvent) -> Bool {
        guard window?.firstResponder === self else { return super.performKeyEquivalent(with: event) }
        let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
        if flags == .command {
            switch event.charactersIgnoringModifiers?.lowercased() {
            case "a": selectAll(nil); return true
            case "c": copy(nil); return true
            case "v": pasteAsPlainText(nil); return true
            case "x": cut(nil); return true
            case "z": undoManager?.undo(); return true
            default: break
            }
        } else if flags == [.command, .shift], event.charactersIgnoringModifiers?.lowercased() == "z" {
            undoManager?.redo()
            return true
        }
        return super.performKeyEquivalent(with: event)
    }
}

private struct FeedbackCategoryChip: View {
    let category: DiagnosticReport.FeedbackCategory
    let isSelected: Bool
    let palette: ControlCenterPalette
    let action: () -> Void
    @State private var hovered = false

    var body: some View {
        Button(action: action) {
            Text(category.title)
                .font(.system(size: 12, weight: isSelected ? .semibold : .regular))
                .foregroundStyle(isSelected ? Color.accentColor : .primary)
                .lineLimit(1)
                .padding(.horizontal, 11)
                .padding(.vertical, 5)
                .background(
                    isSelected
                        ? Color.accentColor.opacity(palette.scheme == .dark ? 0.22 : 0.13)
                        : (hovered ? Color.primary.opacity(palette.scheme == .dark ? 0.13 : 0.09) : palette.tile),
                    in: Capsule()
                )
                .overlay {
                    Capsule()
                        .strokeBorder(
                            isSelected ? Color.accentColor.opacity(0.65) : Color.primary.opacity(0.07),
                            lineWidth: isSelected ? 1 : 0.5
                        )
                }
        }
        .buttonStyle(.plain)
        .onHover { hovered = $0 }
        .accessibilityAddTraits(isSelected ? .isSelected : [])
    }
}
