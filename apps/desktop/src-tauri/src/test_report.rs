use canx_core::TestReportConfig;
use canx_pybridge::{
    ReportBlock, ReportChartSeries, ReportChartThreshold, ReportKeyValue, ReportTraceFrameRow,
    TestCaseRuntime, TestCaseVerdict, TestNodeKind, TestRunSnapshot, TestRunStatus, TestStepEvent,
    TestTreeNode,
};
use chrono::{DateTime, Local, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedReportEntry {
    pub file_name: String,
    pub path: String,
    pub format: String,
    pub size_bytes: u64,
    pub modified_ms: u64,
}

// ============================================================================
// Pure-Rust Utility Functions (zero external crate additions)
// ============================================================================

pub fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(((input.len() + 2) / 3) * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3F) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((n >> 6) & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(n & 0x3F) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 8);
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

pub fn format_epoch_ms(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    if let chrono::LocalResult::Single(dt_utc) = Utc.timestamp_opt(secs, nanos) {
        let local_dt: DateTime<Local> = dt_utc.with_timezone(&Local);
        local_dt.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
    } else {
        ms.to_string()
    }
}

fn format_iso8601_ms(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    if let chrono::LocalResult::Single(dt) = Utc.timestamp_opt(secs, nanos) {
        dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
    } else {
        Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string()
    }
}

pub fn format_time_hms_ms(ms: u64) -> String {
    let secs = (ms / 1000) as i64;
    let nanos = ((ms % 1000) * 1_000_000) as u32;
    if let chrono::LocalResult::Single(dt_utc) = Utc.timestamp_opt(secs, nanos) {
        let local_dt: DateTime<Local> = dt_utc.with_timezone(&Local);
        local_dt.format("%H:%M:%S%.3f").to_string()
    } else {
        format!("{}ms", ms)
    }
}

pub fn detect_image_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("jpg") | Some("jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("svg") => "image/svg+xml",
        Some("bmp") => "image/bmp",
        _ => "application/octet-stream",
    }
}

pub fn sanitize_filename(raw: &str) -> String {
    let mut s = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            s.push(ch);
        } else if !s.ends_with('_') {
            s.push('_');
        }
    }
    let trimmed = s.trim_matches('_').to_string();
    if trimmed.is_empty() {
        "test_report".to_string()
    } else {
        trimmed
    }
}

fn sanitize_anchor_id(raw: &str) -> String {
    let mut out = String::from("tc_");
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else {
            out.push('_');
        }
    }
    out
}

fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim().to_ascii_lowercase();
    if trimmed.starts_with("javascript:") || trimmed.starts_with("vbscript:") {
        return false;
    }
    if trimmed.starts_with("data:") && !trimmed.starts_with("data:image/") {
        return false;
    }
    true
}

/// Strip dangerous tags (`<script>`, `<iframe>`, `<object>`, `<embed>`) and inline event attributes
/// (`on*=`) as well as `javascript:` links from user-supplied HTML fragments.
pub fn sanitize_html_fragment(raw: &str) -> String {
    let mut s = raw.to_string();
    for tag in ["script", "iframe", "object", "embed"] {
        s = strip_html_tag_block(&s, tag);
    }
    strip_dangerous_attrs(&s)
}

fn strip_html_tag_block(input: &str, tag: &str) -> String {
    let open_pat = format!("<{}", tag);
    let close_pat = format!("</{}>", tag);
    let lower = input.to_ascii_lowercase();
    let mut out = String::with_capacity(input.len());
    let mut idx = 0usize;

    while idx < input.len() {
        if let Some(rel_start) = lower[idx..].find(&open_pat) {
            let start = idx + rel_start;
            let after_name = start + open_pat.len();
            let boundary_ok = lower[after_name..]
                .chars()
                .next()
                .map_or(true, |c| c.is_ascii_whitespace() || c == '>' || c == '/');
            if !boundary_ok {
                out.push_str(&input[idx..after_name]);
                idx = after_name;
                continue;
            }
            out.push_str(&input[idx..start]);
            if let Some(tag_end_rel) = lower[start..].find('>') {
                let tag_end = start + tag_end_rel;
                let self_closing = input[start..tag_end].trim_end().ends_with('/');
                if self_closing {
                    idx = tag_end + 1;
                } else if let Some(close_rel) = lower[tag_end + 1..].find(&close_pat) {
                    idx = tag_end + 1 + close_rel + close_pat.len();
                } else {
                    idx = input.len();
                }
            } else {
                idx = input.len();
            }
        } else {
            out.push_str(&input[idx..]);
            break;
        }
    }
    out
}

fn strip_dangerous_attrs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0usize;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            out.push('<');
            i += 1;
            // Copy tag name (and optional '/')
            while i < bytes.len() && bytes[i] != b'>' && !bytes[i].is_ascii_whitespace() {
                out.push(bytes[i] as char);
                i += 1;
            }
            // Parse attributes cleanly until '>'
            while i < bytes.len() && bytes[i] != b'>' {
                if bytes[i].is_ascii_whitespace() {
                    out.push(bytes[i] as char);
                    i += 1;
                    continue;
                }
                if bytes[i] == b'/' {
                    out.push('/');
                    i += 1;
                    continue;
                }
                let name_start = i;
                while i < bytes.len()
                    && bytes[i] != b'='
                    && bytes[i] != b'>'
                    && !bytes[i].is_ascii_whitespace()
                {
                    i += 1;
                }
                let attr_name = &input[name_start..i];
                let attr_lower = attr_name.to_ascii_lowercase();
                let mut j = i;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if j < bytes.len() && bytes[j] == b'=' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                    let val_raw: &str;
                    let val_end: usize;
                    if j < bytes.len() && (bytes[j] == b'"' || bytes[j] == b'\'') {
                        let q = bytes[j];
                        let vs = j + 1;
                        let mut ve = vs;
                        while ve < bytes.len() && bytes[ve] != q {
                            ve += 1;
                        }
                        val_raw = &input[vs..ve];
                        val_end = if ve < bytes.len() { ve + 1 } else { ve };
                    } else {
                        let vs = j;
                        let mut ve = vs;
                        while ve < bytes.len() && !bytes[ve].is_ascii_whitespace() && bytes[ve] != b'>' {
                            ve += 1;
                        }
                        val_raw = &input[vs..ve];
                        val_end = ve;
                    }
                    let drop_event = attr_lower.starts_with("on") && attr_lower.len() > 2;
                    let drop_url = (attr_lower == "href" || attr_lower == "src" || attr_lower == "action")
                        && !is_safe_url(val_raw);
                    if !drop_event && !drop_url {
                        out.push_str(&input[name_start..val_end]);
                    }
                    i = val_end;
                } else {
                    if !(attr_lower.starts_with("on") && attr_lower.len() > 2) {
                        out.push_str(attr_name);
                    }
                }
            }
            if i < bytes.len() && bytes[i] == b'>' {
                out.push('>');
                i += 1;
            }
        } else {
            let ch = input[i..].chars().next().unwrap();
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}

fn resolve_report_asset_path(project_root: &Path, raw: &str) -> PathBuf {
    let p = PathBuf::from(raw);
    if p.is_absolute() {
        p
    } else {
        project_root.join(p)
    }
}

fn load_image_src(
    raw_path: &str,
    embed_images: bool,
    project_root: &Path,
    assets_dir: Option<&Path>,
    assets_rel_prefix: &str,
    counter: &mut usize,
) -> Option<String> {
    let resolved = resolve_report_asset_path(project_root, raw_path);
    let bytes = std::fs::read(&resolved).ok()?;
    let mime = detect_image_mime(&resolved);
    if embed_images || assets_dir.is_none() {
        Some(format!("data:{};base64,{}", mime, encode_base64(&bytes)))
    } else {
        let dir = assets_dir.unwrap();
        let _ = std::fs::create_dir_all(dir);
        *counter += 1;
        let orig_name = resolved
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("image.png");
        let safe_name = format!("{:03}_{}", *counter, orig_name.replace(' ', "_"));
        let dest = dir.join(&safe_name);
        if std::fs::write(&dest, &bytes).is_ok() {
            Some(format!("{}/{}", assets_rel_prefix, safe_name))
        } else {
            Some(format!("data:{};base64,{}", mime, encode_base64(&bytes)))
        }
    }
}

// ============================================================================
// Localization Table (English standard default + Chinese)
// ============================================================================

struct ReportLabels {
    report_title: &'static str,
    nav_overview: &'static str,
    nav_statistics: &'static str,
    nav_case_overview: &'static str,
    nav_details: &'static str,
    filter_placeholder: &'static str,
    failed_only: &'static str,
    expand_all: &'static str,
    collapse_all: &'static str,
    print_pdf: &'static str,
    sec_overview: &'static str,
    sec_setup: &'static str,
    sec_sut: &'static str,
    sec_engineer: &'static str,
    sec_refs: &'static str,
    sec_statistics: &'static str,
    sec_group_stats: &'static str,
    sec_case_overview: &'static str,
    sec_details: &'static str,
    col_ident: &'static str,
    col_group: &'static str,
    col_name: &'static str,
    col_reqs: &'static str,
    col_duration: &'static str,
    col_result: &'static str,
    col_timestamp: &'static str,
    col_step_ident: &'static str,
    col_description: &'static str,
    phase_before_all: &'static str,
    phase_before_each: &'static str,
    phase_body: &'static str,
    phase_after_each: &'static str,
    phase_after_all: &'static str,
    lbl_selected: &'static str,
    lbl_executed: &'static str,
    lbl_passed: &'static str,
    lbl_failed: &'static str,
    lbl_aborted: &'static str,
    lbl_skipped: &'static str,
    lbl_not_run: &'static str,
    lbl_pass_rate: &'static str,
    lbl_total_time: &'static str,
    lbl_project: &'static str,
    lbl_script: &'static str,
    lbl_started: &'static str,
    lbl_finished: &'static str,
    lbl_generated: &'static str,
    lbl_no_data: &'static str,
    lbl_no_steps: &'static str,
    verdict_passed: &'static str,
    verdict_failed: &'static str,
    verdict_aborted: &'static str,
    verdict_skipped: &'static str,
    verdict_running: &'static str,
    verdict_not_run: &'static str,
    verdict_stopped: &'static str,
}

fn labels_for(lang: &str) -> ReportLabels {
    if lang.eq_ignore_ascii_case("zh") || lang.eq_ignore_ascii_case("zh-cn") {
        ReportLabels {
            report_title: "测试报告",
            nav_overview: "1. 测试概览与环境",
            nav_statistics: "2. 统计摘要",
            nav_case_overview: "3. 用例总览",
            nav_details: "4. 详细执行记录",
            filter_placeholder: "搜索用例 / 分组 / ID...",
            failed_only: "仅看失败",
            expand_all: "全部展开",
            collapse_all: "全部折叠",
            print_pdf: "打印 / 导出 PDF",
            sec_overview: "1. 测试概览与环境信息",
            sec_setup: "测试环境与配置",
            sec_sut: "被测对象 (SUT)",
            sec_engineer: "测试工程师与台架",
            sec_refs: "外部参考与需求文档",
            sec_statistics: "2. 统计摘要",
            sec_group_stats: "分组通过率统计",
            sec_case_overview: "3. 用例总览表",
            sec_details: "4. 测试详细过程",
            col_ident: "编号 / ID",
            col_group: "分组",
            col_name: "用例名称",
            col_reqs: "关联需求",
            col_duration: "耗时",
            col_result: "结论",
            col_timestamp: "时间戳",
            col_step_ident: "步骤",
            col_description: "描述 / 富内容证据",
            phase_before_all: "前置准备 (before_all)",
            phase_before_each: "用例准备 (before_each)",
            phase_body: "测试主体 (Test Body)",
            phase_after_each: "用例清理 (after_each)",
            phase_after_all: "收尾清理 (after_all)",
            lbl_selected: "已选",
            lbl_executed: "已执行",
            lbl_passed: "通过",
            lbl_failed: "失败",
            lbl_aborted: "中止",
            lbl_skipped: "跳过",
            lbl_not_run: "未执行",
            lbl_pass_rate: "通过率",
            lbl_total_time: "总耗时",
            lbl_project: "工程名称",
            lbl_script: "测试脚本",
            lbl_started: "开始时间",
            lbl_finished: "结束时间",
            lbl_generated: "报告生成于",
            lbl_no_data: "暂无数据",
            lbl_no_steps: "未记录执行步骤。",
            verdict_passed: "PASS",
            verdict_failed: "FAIL",
            verdict_aborted: "ABORTED",
            verdict_skipped: "SKIPPED",
            verdict_running: "RUNNING",
            verdict_not_run: "NOT RUN",
            verdict_stopped: "STOPPED",
        }
    } else {
        ReportLabels {
            report_title: "Test Report",
            nav_overview: "1. Test Overview",
            nav_statistics: "2. Statistics",
            nav_case_overview: "3. Test Case Overview",
            nav_details: "4. Test Details",
            filter_placeholder: "Filter cases / groups / ID...",
            failed_only: "Failed Only",
            expand_all: "Expand All",
            collapse_all: "Collapse All",
            print_pdf: "Print / Save PDF",
            sec_overview: "1. Test Overview & Environment",
            sec_setup: "Test Setup & Environment",
            sec_sut: "System Under Test (SUT)",
            sec_engineer: "Test Engineer",
            sec_refs: "External References",
            sec_statistics: "2. Statistics",
            sec_group_stats: "Test Group Summary",
            sec_case_overview: "3. Test Case Overview",
            sec_details: "4. Test Details",
            col_ident: "Ident",
            col_group: "Test Group",
            col_name: "Test Case Name",
            col_reqs: "Requirements",
            col_duration: "Duration",
            col_result: "Result",
            col_timestamp: "Timestamp",
            col_step_ident: "Ident",
            col_description: "Description / Rich Content",
            phase_before_all: "Preparation (before_all)",
            phase_before_each: "Preparation (before_each)",
            phase_body: "Test Body",
            phase_after_each: "Completion (after_each)",
            phase_after_all: "Completion (after_all)",
            lbl_selected: "Selected",
            lbl_executed: "Executed",
            lbl_passed: "Passed",
            lbl_failed: "Failed",
            lbl_aborted: "Aborted",
            lbl_skipped: "Skipped",
            lbl_not_run: "Not Run",
            lbl_pass_rate: "Pass Rate",
            lbl_total_time: "Total Time",
            lbl_project: "Project",
            lbl_script: "Script",
            lbl_started: "Start Time",
            lbl_finished: "End Time",
            lbl_generated: "Generated at",
            lbl_no_data: "None specified",
            lbl_no_steps: "No steps recorded.",
            verdict_passed: "PASSED",
            verdict_failed: "FAILED",
            verdict_aborted: "ABORTED",
            verdict_skipped: "SKIPPED",
            verdict_running: "RUNNING",
            verdict_not_run: "NOT RUN",
            verdict_stopped: "STOPPED",
        }
    }
}

fn verdict_meta<'a>(verdict: TestCaseVerdict, labels: &'a ReportLabels) -> (&'static str, &'static str, &'a str) {
    match verdict {
        TestCaseVerdict::Passed => ("pass", "✓", labels.verdict_passed),
        TestCaseVerdict::Failed => ("fail", "✗", labels.verdict_failed),
        TestCaseVerdict::Aborted => ("warn", "⊘", labels.verdict_aborted),
        TestCaseVerdict::Skipped => ("neutral", "–", labels.verdict_skipped),
        TestCaseVerdict::Running => ("run", "●", labels.verdict_running),
        TestCaseVerdict::NotRun => ("neutral", "?", labels.verdict_not_run),
    }
}

// ============================================================================
// Inline Vector SVG Generators (Donut Chart & Interactive Waveform Plot)
// ============================================================================

pub fn render_donut_chart_svg(
    passed: usize,
    failed: usize,
    aborted: usize,
    skipped: usize,
    not_run: usize,
) -> String {
    let total = passed + failed + aborted + skipped + not_run;
    let r = 52.0_f64;
    let cx = 70.0_f64;
    let cy = 70.0_f64;
    let circ = 2.0 * std::f64::consts::PI * r;

    if total == 0 {
        return format!(
            r##"<svg class="donut-svg" viewBox="0 0 140 140" width="140" height="140" role="img" aria-label="Statistics Donut">
  <circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#dce3ec" stroke-width="18"/>
  <text x="{cx}" y="{y1}" text-anchor="middle" class="donut-pct">0%</text>
  <text x="{cx}" y="{y2}" text-anchor="middle" class="donut-sub">0 Cases</text>
</svg>"##,
            cx = cx,
            cy = cy,
            r = r,
            y1 = cy + 4.0,
            y2 = cy + 20.0
        );
    }

    let exec_total = (passed + failed + aborted).max(1);
    let pass_rate = (passed as f64 / exec_total as f64) * 100.0;
    let segments = [
        (passed, "#2e7d32"),
        (failed, "#c62828"),
        (aborted, "#d97706"),
        (skipped, "#64748b"),
        (not_run, "#cbd5e1"),
    ];

    let mut offset = 0.0_f64;
    let mut circles = String::new();
    for (count, color) in segments {
        if count == 0 {
            continue;
        }
        let len = (count as f64 / total as f64) * circ;
        circles.push_str(&format!(
            r##"<circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="{color}" stroke-width="18" stroke-dasharray="{len:.2} {rest:.2}" stroke-dashoffset="{off:.2}" transform="rotate(-90 {cx} {cy})"/>"##,
            cx = cx,
            cy = cy,
            r = r,
            color = color,
            len = len,
            rest = (circ - len).max(0.0),
            off = -offset
        ));
        offset += len;
    }

    format!(
        r##"<svg class="donut-svg" viewBox="0 0 140 140" width="140" height="140" role="img" aria-label="Test Pass Rate {pass_rate:.1}%">
  <circle cx="{cx}" cy="{cy}" r="{r}" fill="none" stroke="#e8eef5" stroke-width="18"/>
  {circles}
  <text x="{cx}" y="{y1}" text-anchor="middle" class="donut-pct">{pass_rate:.0}%</text>
  <text x="{cx}" y="{y2}" text-anchor="middle" class="donut-sub">{total} Cases</text>
</svg>"##,
        cx = cx,
        cy = cy,
        r = r,
        circles = circles,
        y1 = cy + 3.0,
        y2 = cy + 20.0,
        pass_rate = pass_rate,
        total = total
    )
}

pub fn render_waveform_chart_svg(
    title: &str,
    x_label: &str,
    y_label: &str,
    series: &[ReportChartSeries],
    thresholds: &[ReportChartThreshold],
) -> String {
    const PALETTE: &[&str] = &[
        "#1f4e79", "#c62828", "#2e7d32", "#d97706", "#6a1b9a", "#00838f", "#455a64", "#ad1457",
    ];
    let width = 780.0_f64;
    let height = 250.0_f64;
    let pad_l = 60.0_f64;
    let pad_r = 20.0_f64;
    let pad_t = 18.0_f64;
    let pad_b = 38.0_f64;
    let plot_w = width - pad_l - pad_r;
    let plot_h = height - pad_t - pad_b;

    let mut min_x = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut total_pts = 0usize;

    for s in series {
        for &[x, y] in &s.points {
            if x.is_finite() && y.is_finite() {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                total_pts += 1;
            }
        }
    }
    for th in thresholds {
        if th.value.is_finite() {
            min_y = min_y.min(th.value);
            max_y = max_y.max(th.value);
        }
    }

    if total_pts == 0 || !min_x.is_finite() || !min_y.is_finite() {
        return format!(
            "<div class='rich-block chart-block'><div class='block-title'>{}</div><div class='chart-empty'>No waveform samples recorded.</div></div>",
            escape_html(title)
        );
    }

    if (max_x - min_x).abs() < 1e-9 {
        max_x = min_x + 1.0;
    }
    if (max_y - min_y).abs() < 1e-9 {
        let delta = if min_y.abs() > 1.0 { min_y.abs() * 0.1 } else { 1.0 };
        min_y -= delta;
        max_y += delta;
    } else {
        let pad = (max_y - min_y) * 0.08;
        min_y -= pad;
        max_y += pad;
    }

    let x_span = max_x - min_x;
    let y_span = max_y - min_y;
    let map_x = |x: f64| pad_l + ((x - min_x) / x_span) * plot_w;
    let map_y = |y: f64| pad_t + plot_h - ((y - min_y) / y_span) * plot_h;

    let mut grid = String::new();
    for i in 0..=4 {
        let frac = i as f64 / 4.0;
        let gy = pad_t + plot_h * (1.0 - frac);
        let yv = min_y + y_span * frac;
        grid.push_str(&format!(
            "<line x1='{pad_l:.1}' y1='{gy:.1}' x2='{x2:.1}' y2='{gy:.1}' stroke='#e2e8f0' stroke-width='1'/><text x='{tx:.1}' y='{ty:.1}' text-anchor='end' class='axis-tick'>{yv:.2}</text>",
            pad_l = pad_l,
            gy = gy,
            x2 = pad_l + plot_w,
            tx = pad_l - 6.0,
            ty = gy + 3.5,
            yv = yv
        ));
    }
    for i in 0..=5 {
        let frac = i as f64 / 5.0;
        let gx = pad_l + plot_w * frac;
        let xv = min_x + x_span * frac;
        grid.push_str(&format!(
            "<line x1='{gx:.1}' y1='{pad_t:.1}' x2='{gx:.1}' y2='{y2:.1}' stroke='#eef2f6' stroke-width='1'/><text x='{gx:.1}' y='{ty:.1}' text-anchor='middle' class='axis-tick'>{xv:.2}</text>",
            gx = gx,
            pad_t = pad_t,
            y2 = pad_t + plot_h,
            ty = pad_t + plot_h + 15.0,
            xv = xv
        ));
    }

    let mut th_svg = String::new();
    for th in thresholds {
        if !th.value.is_finite() {
            continue;
        }
        let ty = map_y(th.value);
        let col = th.color.as_deref().unwrap_or("#d97706");
        let lbl = if th.label.is_empty() {
            format!("Limit {:.2}", th.value)
        } else {
            format!("{} ({:.2})", th.label, th.value)
        };
        th_svg.push_str(&format!(
            "<line x1='{pad_l:.1}' y1='{ty:.1}' x2='{x2:.1}' y2='{ty:.1}' stroke='{col}' stroke-width='1.5' stroke-dasharray='5,4'/><text x='{lx:.1}' y='{ly:.1}' text-anchor='end' fill='{col}' font-size='10' font-weight='600'>{lbl}</text>",
            pad_l = pad_l,
            ty = ty,
            x2 = pad_l + plot_w,
            col = escape_html(col),
            lx = pad_l + plot_w - 4.0,
            ly = (ty - 4.0).max(pad_t + 10.0),
            lbl = escape_html(&lbl)
        ));
    }

    let mut paths_svg = String::new();
    let mut legend_html = String::new();
    for (si, s) in series.iter().enumerate() {
        let color = s
            .color
            .as_deref()
            .filter(|c| !c.trim().is_empty())
            .unwrap_or(PALETTE[si % PALETTE.len()]);
        let valid_pts: Vec<[f64; 2]> = s
            .points
            .iter()
            .copied()
            .filter(|p| p[0].is_finite() && p[1].is_finite())
            .collect();
        if valid_pts.is_empty() {
            continue;
        }
        let mut s_min = f64::INFINITY;
        let mut s_max = f64::NEG_INFINITY;
        let mut pts_attr = String::with_capacity(valid_pts.len() * 14);
        for (pi, &[x, y]) in valid_pts.iter().enumerate() {
            s_min = s_min.min(y);
            s_max = s_max.max(y);
            if pi > 0 {
                pts_attr.push(' ');
            }
            pts_attr.push_str(&format!("{:.1},{:.1}", map_x(x), map_y(y)));
        }
        let s_last = valid_pts.last().unwrap()[1];
        paths_svg.push_str(&format!(
            "<polyline fill='none' stroke='{color}' stroke-width='2' stroke-linejoin='round' points='{pts}'/>",
            color = escape_html(color),
            pts = pts_attr
        ));
        if valid_pts.len() <= 24 {
            for &[x, y] in &valid_pts {
                paths_svg.push_str(&format!(
                    "<circle cx='{cx:.1}' cy='{cy:.1}' r='2.5' fill='{color}'><title>{name}: ({x:.3}, {y:.3}) {unit}</title></circle>",
                    cx = map_x(x),
                    cy = map_y(y),
                    color = escape_html(color),
                    name = escape_html(&s.name),
                    x = x,
                    y = y,
                    unit = escape_html(&s.unit)
                ));
            }
        }
        let unit_sfx = if s.unit.is_empty() {
            String::new()
        } else {
            format!(" {}", escape_html(&s.unit))
        };
        legend_html.push_str(&format!(
            "<span class='chart-leg-item'><span class='chart-swatch' style='background:{color}'></span><strong>{name}</strong> <span class='mono muted'>[min {min:.2}, max {max:.2}, last {last:.2}{u}]</span></span>",
            color = escape_html(color),
            name = escape_html(&s.name),
            min = s_min,
            max = s_max,
            last = s_last,
            u = unit_sfx
        ));
    }

    let x_lbl_esc = escape_html(if x_label.is_empty() { "Time (s)" } else { x_label });
    let y_lbl_svg = if y_label.is_empty() {
        String::new()
    } else {
        format!(
            "<text x='14' y='{my:.1}' text-anchor='middle' transform='rotate(-90 14 {my:.1})' class='axis-lbl'>{yl}</text>",
            my = pad_t + plot_h / 2.0,
            yl = escape_html(y_label)
        )
    };

    format!(
        r##"<div class="rich-block chart-block">
  <div class="block-title">{title}</div>
  <div class="chart-wrap" data-min-x="{min_x:.6}" data-max-x="{max_x:.6}" data-min-y="{min_y:.6}" data-max-y="{max_y:.6}" data-pad-l="{pad_l}" data-pad-r="{pad_r}" data-pad-t="{pad_t}" data-pad-b="{pad_b}" data-w="{width}" data-h="{height}">
    <svg class="waveform-svg" viewBox="0 0 {width} {height}" preserveAspectRatio="xMidYMid meet">
      <rect x="{pad_l}" y="{pad_t}" width="{plot_w}" height="{plot_h}" fill="#ffffff" stroke="#b9c6d4" stroke-width="1"/>
      {grid}
      {th_svg}
      {paths_svg}
      <line class="chart-xhair" x1="0" y1="{pad_t}" x2="0" y2="{y2}" stroke="#1f4e79" stroke-width="1" stroke-dasharray="3,2" style="display:none"/>
      <text x="{mx:.1}" y="{xly:.1}" text-anchor="middle" class="axis-lbl">{xl}</text>
      {y_lbl_svg}
    </svg>
    <div class="chart-tooltip" style="display:none"></div>
  </div>
  <div class="chart-legend">{legend_html}</div>
</div>"##,
        title = escape_html(title),
        min_x = min_x,
        max_x = max_x,
        min_y = min_y,
        max_y = max_y,
        pad_l = pad_l,
        pad_r = pad_r,
        pad_t = pad_t,
        pad_b = pad_b,
        width = width,
        height = height,
        plot_w = plot_w,
        plot_h = plot_h,
        grid = grid,
        th_svg = th_svg,
        paths_svg = paths_svg,
        y2 = pad_t + plot_h,
        mx = pad_l + plot_w / 2.0,
        xly = height - 6.0,
        xl = x_lbl_esc,
        y_lbl_svg = y_lbl_svg,
        legend_html = legend_html
    )
}

// ============================================================================
// Rich Content Block Renderers
// ============================================================================

fn render_report_block(
    block: &ReportBlock,
    embed_images: bool,
    project_root: &Path,
    assets_dir: Option<&Path>,
    assets_rel_prefix: &str,
    img_counter: &mut usize,
) -> String {
    match block {
        ReportBlock::Table {
            title,
            headers,
            rows,
            cell_styles,
            status,
        } => {
            let st_cls = status
                .as_deref()
                .filter(|s| matches!(*s, "pass" | "fail" | "warn" | "info"))
                .unwrap_or("");
            let mut html = format!(
                "<div class='rich-block {}'><div class='block-title'>{}</div><table class='rich-table'><thead><tr>",
                st_cls,
                escape_html(title)
            );
            for h in headers {
                html.push_str(&format!("<th>{}</th>", escape_html(h)));
            }
            html.push_str("</tr></thead><tbody>");
            for (ri, r) in rows.iter().enumerate() {
                html.push_str("<tr>");
                for (ci, c) in r.iter().enumerate() {
                    let key = format!("{},{}", ri, ci);
                    let cls = cell_styles
                        .get(&key)
                        .map(|s| format!(" class='cell-{}'", escape_html(s)))
                        .unwrap_or_default();
                    html.push_str(&format!("<td{}>{}</td>", cls, escape_html(c)));
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table></div>");
            html
        }
        ReportBlock::KvTable { title, items } => {
            let mut html = format!(
                "<div class='rich-block'><div class='block-title'>{}</div><table class='kv-table'><tbody>",
                escape_html(title)
            );
            for kv in items {
                html.push_str(&format!(
                    "<tr><th>{}</th><td>{}</td></tr>",
                    escape_html(&kv.key),
                    escape_html(&kv.value)
                ));
            }
            html.push_str("</tbody></table></div>");
            html
        }
        ReportBlock::CheckTable { title, rows } => {
            let mut html = format!(
                "<div class='rich-block'><div class='block-title'>{}</div><table class='rich-table check-table'><thead><tr><th>Parameter</th><th>Expected</th><th>Actual</th><th>Tolerance</th><th>Result</th></tr></thead><tbody>",
                escape_html(title)
            );
            for r in rows {
                let v_low = r.verdict.to_ascii_lowercase();
                let v_cls = match v_low.as_str() {
                    "pass" | "passed" => "pass",
                    "fail" | "failed" => "fail",
                    "warn" | "warning" => "warn",
                    _ => "neutral",
                };
                let unit = if r.unit.is_empty() {
                    String::new()
                } else {
                    format!(" {}", escape_html(&r.unit))
                };
                html.push_str(&format!(
                    "<tr><td><strong>{}</strong></td><td class='mono'>{}{}</td><td class='mono'>{}{}</td><td class='mono'>{}</td><td class='cell-{}'><span class='badge {}'>{}</span></td></tr>",
                    escape_html(&r.name),
                    escape_html(&r.expected),
                    unit,
                    escape_html(&r.actual),
                    unit,
                    escape_html(r.tolerance.as_deref().unwrap_or("—")),
                    v_cls,
                    v_cls,
                    escape_html(&r.verdict.to_uppercase())
                ));
            }
            html.push_str("</tbody></table></div>");
            html
        }
        ReportBlock::Image {
            caption,
            path,
            data_uri,
            width,
            height,
        } => {
            let resolved_src = if let Some(uri) = data_uri.as_deref().filter(|u| u.starts_with("data:image/")) {
                Some(uri.to_string())
            } else if let Some(p) = path.as_deref().filter(|s| !s.trim().is_empty()) {
                load_image_src(p, embed_images, project_root, assets_dir, assets_rel_prefix, img_counter)
            } else {
                None
            };
            let mut style_attr = String::new();
            if let Some(w) = width.as_deref().filter(|s| !s.trim().is_empty()) {
                style_attr.push_str(&format!("width:{};", escape_html(w)));
            }
            if let Some(h) = height.as_deref().filter(|s| !s.trim().is_empty()) {
                style_attr.push_str(&format!("height:{};", escape_html(h)));
            }
            match resolved_src {
                Some(src) => format!(
                    "<figure class='rich-block img-block'><img class='report-img' src='{src}' alt='{cap}' style='{st}' onclick='openLightbox(this.src, this.alt)'/>{figcap}</figure>",
                    src = escape_html(&src),
                    cap = escape_html(caption),
                    st = style_attr,
                    figcap = if caption.is_empty() {
                        String::new()
                    } else {
                        format!("<figcaption>{}</figcaption>", escape_html(caption))
                    }
                ),
                None => format!(
                    "<div class='rich-block img-missing'>[Image unavailable: {} {}]</div>",
                    escape_html(caption),
                    escape_html(path.as_deref().unwrap_or(""))
                ),
            }
        }
        ReportBlock::Chart {
            title,
            x_label,
            y_label,
            series,
            thresholds,
        } => render_waveform_chart_svg(title, x_label, y_label, series, thresholds),
        ReportBlock::TraceSnippet { title, frames } => render_trace_snippet(title, frames),
        ReportBlock::HexDump {
            title,
            data,
            annotation,
        } => render_hex_dump(title, data, annotation),
        ReportBlock::Code {
            title,
            content,
            lang,
        } => format!(
            "<div class='rich-block code-block'><div class='block-title'>{} <span class='lang-tag'>{}</span></div><pre class='code-pre'>{}</pre></div>",
            escape_html(title),
            escape_html(if lang.is_empty() { "text" } else { lang }),
            escape_html(content)
        ),
        ReportBlock::Comment { text } => format!(
            "<div class='comment-callout'>{}</div>",
            escape_html(text)
        ),
        ReportBlock::ExternalRef {
            title,
            url,
            description,
        } => {
            let safe_href = if is_safe_url(url) { url.as_str() } else { "#" };
            let desc = if description.is_empty() {
                String::new()
            } else {
                format!("<span class='ref-desc'> — {}</span>", escape_html(description))
            };
            format!(
                "<div class='ext-ref-card'><a href='{}' target='_blank' rel='noopener noreferrer'>{}</a>{}</div>",
                escape_html(safe_href),
                escape_html(title),
                desc
            )
        }
        ReportBlock::Html { title, html } => {
            let sanitized = sanitize_html_fragment(html);
            let hdr = if title.is_empty() {
                String::new()
            } else {
                format!("<div class='block-title'>{}</div>", escape_html(title))
            };
            format!("<div class='rich-block custom-html-block'>{}{}</div>", hdr, sanitized)
        }
    }
}

fn render_trace_snippet(title: &str, frames: &[ReportTraceFrameRow]) -> String {
    let mut rows = String::new();
    for f in frames {
        let id_str = if f.is_extended {
            format!("0x{:08X}", f.id)
        } else {
            format!("0x{:03X}", f.id)
        };
        let fd_tag = if f.is_fd { " FD" } else { "" };
        let msg_part = match &f.message_name {
            Some(m) if !m.is_empty() => format!("<strong>{}</strong>", escape_html(m)),
            _ => String::new(),
        };
        let sig_part = if f.signals_summary.is_empty() {
            String::new()
        } else if msg_part.is_empty() {
            escape_html(&f.signals_summary)
        } else {
            format!(" — {}", escape_html(&f.signals_summary))
        };
        rows.push_str(&format!(
            "<tr><td class='mono'>{:.6}</td><td>{}</td><td class='mono'>CH{}</td><td class='mono'>{}</td><td class='mono'>{}{}</td><td class='mono'>{}</td><td class='mono'>{}</td><td>{}{}</td></tr>",
            f.timestamp_sec,
            escape_html(&f.bus_id),
            f.channel,
            id_str,
            escape_html(&f.direction.to_uppercase()),
            fd_tag,
            f.dlc,
            escape_html(&f.data_hex),
            msg_part,
            sig_part
        ));
    }
    if rows.is_empty() {
        rows.push_str("<tr><td colspan='8' class='muted'>No CAN frames captured.</td></tr>");
    }
    format!(
        "<details class='rich-block trace-block' {open}><summary class='block-title'>{} ({} frames)</summary><div class='table-scroll'><table class='rich-table trace-table'><thead><tr><th>Time (s)</th><th>Bus</th><th>Ch</th><th>ID</th><th>Dir</th><th>DLC</th><th>Data (Hex)</th><th>Message &amp; Signals</th></tr></thead><tbody>{}</tbody></table></div></details>",
        escape_html(title),
        frames.len(),
        rows,
        open = if frames.len() <= 25 { "open" } else { "" }
    )
}

fn render_hex_dump(title: &str, data: &[u8], annotation: &str) -> String {
    let mut lines = String::new();
    for (row_idx, chunk) in data.chunks(16).enumerate() {
        let mut hex = String::with_capacity(48);
        let mut ascii = String::with_capacity(16);
        for i in 0..16 {
            if i == 8 {
                hex.push(' ');
            }
            if let Some(&b) = chunk.get(i) {
                hex.push_str(&format!("{:02X} ", b));
                if b.is_ascii_graphic() || b == b' ' {
                    ascii.push(b as char);
                } else {
                    ascii.push('.');
                }
            } else {
                hex.push_str("   ");
                ascii.push(' ');
            }
        }
        lines.push_str(&format!(
            "{:04X}:  {} |{}|\n",
            row_idx * 16,
            hex,
            escape_html(&ascii)
        ));
    }
    if lines.is_empty() {
        lines.push_str("(empty buffer)\n");
    }
    let ann = if annotation.is_empty() {
        String::new()
    } else {
        format!("<div class='hex-ann'>{}</div>", escape_html(annotation))
    };
    format!(
        "<div class='rich-block hex-block'><div class='block-title'>{} ({} bytes)</div>{}<pre class='code-pre'>{}</pre></div>",
        escape_html(title),
        data.len(),
        ann,
        lines
    )
}

// ============================================================================
// Group Tree Construction & Statistics Rollup
// ============================================================================

struct GroupRollup {
    name: String,
    total: usize,
    passed: usize,
    failed: usize,
    aborted: usize,
    skipped: usize,
    runtime_ms: u64,
}

fn build_effective_tree(snap: &TestRunSnapshot) -> Vec<TestTreeNode> {
    if !snap.tree.is_empty() {
        return snap.tree.clone();
    }
    // Fallback: synthesize tree from snap.cases sorted by start time
    let mut case_list: Vec<&TestCaseRuntime> = snap.cases.values().collect();
    case_list.sort_by_key(|c| (c.started_at_ms.unwrap_or(u64::MAX), c.case_id.clone()));

    let mut roots: Vec<TestTreeNode> = Vec::new();
    for c in case_list {
        let leaf = TestTreeNode {
            id: c.case_id.clone(),
            name: c.name.clone(),
            kind: TestNodeKind::Case,
            description: c.description.clone(),
            timeout_sec: None,
            req_ids: c.req_ids.clone(),
            tags: c.tags.clone(),
            children: Vec::new(),
        };
        if c.group_path.is_empty() {
            roots.push(leaf);
        } else {
            insert_into_group_path(&mut roots, &c.group_path, leaf);
        }
    }
    roots
}

fn insert_into_group_path(nodes: &mut Vec<TestTreeNode>, path: &[String], leaf: TestTreeNode) {
    if path.is_empty() {
        nodes.push(leaf);
        return;
    }
    let head = &path[0];
    let pos = nodes
        .iter()
        .position(|n| n.kind == TestNodeKind::Group && n.name == *head);
    let idx = match pos {
        Some(i) => i,
        None => {
            nodes.push(TestTreeNode {
                id: format!("grp_{}", sanitize_filename(head)),
                name: head.clone(),
                kind: TestNodeKind::Group,
                description: String::new(),
                timeout_sec: None,
                req_ids: Vec::new(),
                tags: Vec::new(),
                children: Vec::new(),
            });
            nodes.len() - 1
        }
    };
    insert_into_group_path(&mut nodes[idx].children, &path[1..], leaf);
}

fn rollup_node_verdict(node: &TestTreeNode, cases: &HashMap<String, TestCaseRuntime>) -> TestCaseVerdict {
    if node.kind == TestNodeKind::Case {
        return cases
            .get(&node.id)
            .map(|c| c.verdict)
            .unwrap_or(TestCaseVerdict::NotRun);
    }
    let mut has_fail = false;
    let mut has_abort = false;
    let mut has_pass = false;
    let mut has_run = false;
    for child in &node.children {
        match rollup_node_verdict(child, cases) {
            TestCaseVerdict::Failed => has_fail = true,
            TestCaseVerdict::Aborted => has_abort = true,
            TestCaseVerdict::Passed => has_pass = true,
            TestCaseVerdict::Running => has_run = true,
            _ => {}
        }
    }
    if has_run {
        TestCaseVerdict::Running
    } else if has_fail {
        TestCaseVerdict::Failed
    } else if has_abort {
        TestCaseVerdict::Aborted
    } else if has_pass {
        TestCaseVerdict::Passed
    } else {
        TestCaseVerdict::NotRun
    }
}

fn collect_ordered_case_ids(nodes: &[TestTreeNode], out: &mut Vec<String>) {
    for n in nodes {
        if n.kind == TestNodeKind::Case {
            out.push(n.id.clone());
        } else {
            collect_ordered_case_ids(&n.children, out);
        }
    }
}

fn compute_group_rollups(snap: &TestRunSnapshot) -> Vec<GroupRollup> {
    let mut map: HashMap<String, GroupRollup> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut case_list: Vec<&TestCaseRuntime> = snap.cases.values().collect();
    case_list.sort_by_key(|c| (c.started_at_ms.unwrap_or(u64::MAX), c.case_id.clone()));

    for c in case_list {
        let gname = if c.group_path.is_empty() {
            "(Root)".to_string()
        } else {
            c.group_path.join(" / ")
        };
        if !map.contains_key(&gname) {
            order.push(gname.clone());
            map.insert(
                gname.clone(),
                GroupRollup {
                    name: gname.clone(),
                    total: 0,
                    passed: 0,
                    failed: 0,
                    aborted: 0,
                    skipped: 0,
                    runtime_ms: 0,
                },
            );
        }
        let g = map.get_mut(&gname).unwrap();
        g.total += 1;
        g.runtime_ms += c.runtime_ms;
        match c.verdict {
            TestCaseVerdict::Passed => g.passed += 1,
            TestCaseVerdict::Failed => g.failed += 1,
            TestCaseVerdict::Aborted => g.aborted += 1,
            TestCaseVerdict::Skipped => g.skipped += 1,
            _ => {}
        }
    }
    order.into_iter().filter_map(|k| map.remove(&k)).collect()
}

fn render_kv_section_table(items: &[ReportKeyValue], empty_label: &str) -> String {
    if items.is_empty() {
        return format!("<div class='empty-info'>{}</div>", escape_html(empty_label));
    }
    let mut html = String::from("<table class='info-table'><tbody>");
    for kv in items {
        html.push_str(&format!(
            "<tr><th>{}</th><td>{}</td></tr>",
            escape_html(&kv.key),
            escape_html(&kv.value)
        ));
    }
    html.push_str("</tbody></table>");
    html
}

fn phase_label<'a>(phase: Option<&str>, labels: &'a ReportLabels) -> &'a str {
    match phase {
        Some("before_all") => labels.phase_before_all,
        Some("before_each") => labels.phase_before_each,
        Some("after_each") => labels.phase_after_each,
        Some("after_all") => labels.phase_after_all,
        _ => labels.phase_body,
    }
}

// ============================================================================
// Main Industrial HTML Report Renderer
// ============================================================================

pub fn render_html_report(
    project_name: &str,
    snap: &TestRunSnapshot,
    cfg: &TestReportConfig,
    project_root: &Path,
    assets_dir: Option<&Path>,
    assets_rel_prefix: &str,
) -> String {
    let labels = labels_for(&cfg.language);
    let effective_title = cfg
        .report_title
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| snap.report_meta.title.as_deref().filter(|s| !s.trim().is_empty()))
        .unwrap_or(&snap.suite_name);

    let theme_cls = match cfg.theme.as_str() {
        "industrial_compact" | "canoe_compact" => "theme-compact",
        "modern_light" => "theme-modern",
        _ => "theme-classic",
    };

    let (overall_cls, overall_text) = if snap.failed_count > 0 {
        ("fail", format!("{} ({})", labels.verdict_failed, snap.failed_count))
    } else if snap.aborted_count > 0 || snap.status == TestRunStatus::Stopped {
        ("warn", labels.verdict_stopped.to_string())
    } else if snap.passed_count > 0 {
        ("pass", format!("{} ({})", labels.verdict_passed, snap.passed_count))
    } else {
        ("neutral", labels.verdict_not_run.to_string())
    };

    let mut img_counter = 0usize;
    let logo_html = cfg
        .logo_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .and_then(|p| {
            load_image_src(
                p,
                cfg.embed_images,
                project_root,
                assets_dir,
                assets_rel_prefix,
                &mut img_counter,
            )
        })
        .map(|src| format!("<img class='banner-logo' src='{}' alt='Logo'/>", escape_html(&src)))
        .unwrap_or_default();

    let tree = build_effective_tree(snap);
    let mut tree_order = Vec::new();
    collect_ordered_case_ids(&tree, &mut tree_order);
    let tree_set: HashSet<String> = tree_order.iter().cloned().collect();

    // Also include any runtime cases not listed in discovery tree
    let mut extra_cases: Vec<&TestCaseRuntime> = snap
        .cases
        .values()
        .filter(|c| !tree_set.contains(&c.case_id))
        .collect();
    extra_cases.sort_by_key(|c| (c.started_at_ms.unwrap_or(u64::MAX), c.case_id.clone()));

    let mut executed_cases: Vec<&TestCaseRuntime> = tree_order
        .iter()
        .filter_map(|id| snap.cases.get(id))
        .collect();
    executed_cases.extend(extra_cases);

    // Sidebar Navigation Tree
    let mut nav_tree_html = String::new();
    fn render_nav_nodes(
        nodes: &[TestTreeNode],
        cases: &HashMap<String, TestCaseRuntime>,
        labels: &ReportLabels,
        prefix: &str,
        out: &mut String,
    ) {
        for (idx, n) in nodes.iter().enumerate() {
            let num = if prefix.is_empty() {
                format!("4.{}", idx + 1)
            } else {
                format!("{}.{}", prefix, idx + 1)
            };
            let v = rollup_node_verdict(n, cases);
            let (cls, icon, _) = verdict_meta(v, labels);
            if n.kind == TestNodeKind::Group {
                out.push_str(&format!(
                    "<div class='nav-group'><div class='nav-group-hdr'><span class='nav-ico {cls}'>{icon}</span><span class='nav-num'>{num}</span><span class='nav-txt'>{name}</span></div><div class='nav-group-children'>",
                    cls = cls,
                    icon = icon,
                    num = num,
                    name = escape_html(&n.name)
                ));
                render_nav_nodes(&n.children, cases, labels, &num, out);
                out.push_str("</div></div>");
            } else {
                let anchor = sanitize_anchor_id(&n.id);
                let search_key = format!("{} {}", n.id, n.name).to_ascii_lowercase();
                out.push_str(&format!(
                    "<a class='nav-case' href='#{anchor}' data-case-id='{anchor}' data-verdict='{cls}' data-search='{skey}' onclick='jumpToCase(\"{anchor}\")'><span class='nav-ico {cls}'>{icon}</span><span class='nav-num'>{num}</span><span class='nav-txt' title='{name}'>{name}</span></a>",
                    anchor = anchor,
                    cls = cls,
                    icon = icon,
                    num = num,
                    skey = escape_html(&search_key),
                    name = escape_html(&n.name)
                ));
            }
        }
    }
    render_nav_nodes(&tree, &snap.cases, &labels, "", &mut nav_tree_html);

    // Section 1: Test Setup & Environment, SUT, Engineer, External Refs
    let mut setup_items = vec![
        ReportKeyValue {
            key: labels.lbl_project.to_string(),
            value: project_name.to_string(),
        },
        ReportKeyValue {
            key: labels.lbl_script.to_string(),
            value: snap.script_path.clone(),
        },
        ReportKeyValue {
            key: labels.lbl_started.to_string(),
            value: snap
                .started_at_ms
                .map(format_epoch_ms)
                .unwrap_or_else(|| "—".to_string()),
        },
        ReportKeyValue {
            key: labels.lbl_finished.to_string(),
            value: snap
                .finished_at_ms
                .map(format_epoch_ms)
                .unwrap_or_else(|| "—".to_string()),
        },
        ReportKeyValue {
            key: labels.lbl_total_time.to_string(),
            value: format!("{:.3} s", snap.elapsed_ms as f64 / 1000.0),
        },
    ];
    if cfg.include_environment_info {
        setup_items.extend(snap.report_meta.environment_info.iter().cloned());
    }
    setup_items.extend(snap.report_meta.setup_info.iter().cloned());

    let sut_html = render_kv_section_table(&snap.report_meta.sut_info, labels.lbl_no_data);
    let eng_html = render_kv_section_table(&snap.report_meta.engineer_info, labels.lbl_no_data);
    let setup_html = render_kv_section_table(&setup_items, labels.lbl_no_data);

    let refs_html = if snap.report_meta.external_refs.is_empty() {
        String::new()
    } else {
        let mut rlist = String::new();
        for rf in &snap.report_meta.external_refs {
            let safe_href = if is_safe_url(&rf.url) {
                rf.url.as_str()
            } else {
                "#"
            };
            let desc = if rf.description.is_empty() {
                String::new()
            } else {
                format!(" <span class='muted'>— {}</span>", escape_html(&rf.description))
            };
            rlist.push_str(&format!(
                "<li><a href='{}' target='_blank' rel='noopener noreferrer'>{}</a>{}</li>",
                escape_html(safe_href),
                escape_html(&rf.title),
                desc
            ));
        }
        format!(
            "<div class='info-card info-card-full'><div class='info-card-hdr'>{title}</div><ul class='refs-list'>{rlist}</ul></div>",
            title = escape_html(labels.sec_refs),
            rlist = rlist
        )
    };

    // Section 2: Statistics (SVG Donut + Stacked Bar + KPI Cards + Group Rollup)
    let total_cases = snap.total_selected.max(executed_cases.len());
    let not_run_cnt = total_cases
        .saturating_sub(snap.passed_count + snap.failed_count + snap.aborted_count + snap.skipped_count);
    let exec_denom = (snap.passed_count + snap.failed_count + snap.aborted_count).max(1);
    let pass_rate = if snap.executed_count == 0 {
        0.0
    } else {
        (snap.passed_count as f64 / exec_denom as f64) * 100.0
    };
    let donut_svg = render_donut_chart_svg(
        snap.passed_count,
        snap.failed_count,
        snap.aborted_count,
        snap.skipped_count,
        not_run_cnt,
    );

    let pct_of = |n: usize| -> f64 {
        if total_cases == 0 {
            0.0
        } else {
            (n as f64 / total_cases as f64) * 100.0
        }
    };
    let stacked_bar = format!(
        "<div class='stacked-bar'>
          <div class='sb-seg sb-pass' style='width:{:.2}%' title='Passed: {}'></div>
          <div class='sb-seg sb-fail' style='width:{:.2}%' title='Failed: {}'></div>
          <div class='sb-seg sb-warn' style='width:{:.2}%' title='Aborted: {}'></div>
          <div class='sb-seg sb-skip' style='width:{:.2}%' title='Skipped: {}'></div>
        </div>",
        pct_of(snap.passed_count),
        snap.passed_count,
        pct_of(snap.failed_count),
        snap.failed_count,
        pct_of(snap.aborted_count),
        snap.aborted_count,
        pct_of(snap.skipped_count),
        snap.skipped_count
    );

    let group_rollups = compute_group_rollups(snap);
    let mut group_stats_rows = String::new();
    for g in &group_rollups {
        let g_denom = (g.passed + g.failed + g.aborted).max(1);
        let g_rate = (g.passed as f64 / g_denom as f64) * 100.0;
        let rate_cls = if g.failed > 0 {
            "fail"
        } else if g.passed > 0 {
            "pass"
        } else {
            "neutral"
        };
        group_stats_rows.push_str(&format!(
            "<tr><td>{}</td><td class='mono'>{}</td><td class='mono txt-pass'>{}</td><td class='mono txt-fail'>{}</td><td class='mono txt-warn'>{}</td><td class='mono'><span class='badge {}'>{:.1}%</span></td><td class='mono'>{}s</td></tr>",
            escape_html(&g.name),
            g.total,
            g.passed,
            g.failed,
            g.aborted,
            rate_cls,
            g_rate,
            format!("{:.3}", g.runtime_ms as f64 / 1000.0)
        ));
    }

    // Section 3: Test Case Overview Table
    let mut overview_rows = String::new();
    for (idx, c) in executed_cases.iter().enumerate() {
        let anchor = sanitize_anchor_id(&c.case_id);
        let (v_cls, v_ico, v_lbl) = verdict_meta(c.verdict, &labels);
        let group_str = if c.group_path.is_empty() {
            "—".to_string()
        } else {
            escape_html(&c.group_path.join(" / "))
        };
        let req_badges = c
            .req_ids
            .iter()
            .map(|r| format!("<span class='req-pill'>{}</span>", escape_html(r)))
            .collect::<Vec<_>>()
            .join(" ");
        let skey = format!("{} {} {}", c.case_id, c.name, group_str).to_ascii_lowercase();
        overview_rows.push_str(&format!(
            "<tr class='ov-row ov-{v_cls}' data-case-id='{anchor}' data-verdict='{v_cls}' data-search='{skey}' onclick='jumpToCase(\"{anchor}\")'>
              <td class='mono'>{num}</td>
              <td class='mono'><strong>{cid}</strong></td>
              <td class='muted'>{grp}</td>
              <td>{name}</td>
              <td>{reqs}</td>
              <td class='mono right'>{dur:.3} s</td>
              <td class='cell-{v_cls}'><span class='badge {v_cls}'>{v_ico} {v_lbl}</span></td>
            </tr>",
            v_cls = v_cls,
            anchor = anchor,
            skey = escape_html(&skey),
            num = idx + 1,
            cid = escape_html(&c.case_id),
            grp = group_str,
            name = escape_html(&c.name),
            reqs = if req_badges.is_empty() { "—".to_string() } else { req_badges },
            dur = c.runtime_ms as f64 / 1000.0,
            v_ico = v_ico,
            v_lbl = v_lbl
        ));
    }

    // Section 4: Hierarchical Test Details
    let mut details_html = String::new();
    let steps_by_case: HashMap<&str, Vec<&TestStepEvent>> = {
        let mut m: HashMap<&str, Vec<&TestStepEvent>> = HashMap::new();
        for st in &snap.steps {
            m.entry(st.case_id.as_str()).or_default().push(st);
        }
        m
    };

    #[allow(clippy::too_many_arguments)]
    fn render_case_card(
        c: &TestCaseRuntime,
        num: &str,
        steps: &[&TestStepEvent],
        labels: &ReportLabels,
        embed_images: bool,
        project_root: &Path,
        assets_dir: Option<&Path>,
        assets_rel_prefix: &str,
        img_counter: &mut usize,
    ) -> String {
        let anchor = sanitize_anchor_id(&c.case_id);
        let (v_cls, v_ico, v_lbl) = verdict_meta(c.verdict, labels);
        let group_str = if c.group_path.is_empty() {
            "—".to_string()
        } else {
            escape_html(&c.group_path.join(" / "))
        };
        let skey = format!("{} {} {}", c.case_id, c.name, c.group_path.join(" ")).to_ascii_lowercase();

        let mut meta_pills = String::new();
        for r in &c.req_ids {
            meta_pills.push_str(&format!("<span class='req-pill'>{}</span>", escape_html(r)));
        }
        for r in &c.requirements {
            if !c.req_ids.contains(&r.id) {
                if let Some(url) = r.url.as_deref().filter(|u| is_safe_url(u)) {
                    meta_pills.push_str(&format!(
                        "<a class='req-pill' href='{}' target='_blank' rel='noopener noreferrer'>{}</a>",
                        escape_html(url),
                        escape_html(&r.id)
                    ));
                } else {
                    meta_pills.push_str(&format!(
                        "<span class='req-pill' title='{}'>{}</span>",
                        escape_html(&r.title),
                        escape_html(&r.id)
                    ));
                }
            }
        }
        for t in &c.tags {
            meta_pills.push_str(&format!("<span class='tag-pill'>#{}</span>", escape_html(t)));
        }

        let desc_block = if c.description.trim().is_empty() {
            String::new()
        } else {
            format!("<div class='case-desc'>{}</div>", escape_html(&c.description))
        };

        let err_block = match &c.error {
            Some(e) if !e.trim().is_empty() => {
                format!("<div class='err-box'><pre>{}</pre></div>", escape_html(e))
            }
            _ => String::new(),
        };

        let mut steps_rows = String::new();
        let mut last_phase: Option<&str> = None;
        for st in steps {
            let cur_phase = st.phase.as_deref().unwrap_or("body");
            if last_phase != Some(cur_phase) {
                last_phase = Some(cur_phase);
                let pl = phase_label(Some(cur_phase), labels);
                steps_rows.push_str(&format!(
                    "<tr class='phase-row phase-{p}'><td colspan='4'>{lbl}</td></tr>",
                    p = escape_html(cur_phase),
                    lbl = escape_html(pl)
                ));
            }
            let (lv_cls, lv_lbl) = match st.level.as_str() {
                "pass" => ("pass", "PASS"),
                "fail" => ("fail", "FAIL"),
                "error" => ("fail", "ERROR"),
                "warn" => ("warn", "WARN"),
                "step" => ("step", "STEP"),
                _ => ("neutral", "INFO"),
            };
            let indent_px = (st.indent as usize).min(6) * 18;
            let detail_html = match &st.detail {
                Some(d) if !d.trim().is_empty() => {
                    format!("<pre class='step-detail'>{}</pre>", escape_html(d))
                }
                _ => String::new(),
            };
            let block_html = match &st.block {
                Some(blk) => render_report_block(
                    blk,
                    embed_images,
                    project_root,
                    assets_dir,
                    assets_rel_prefix,
                    img_counter,
                ),
                None => String::new(),
            };
            let msg_html = if matches!(st.block, Some(ReportBlock::Comment { .. })) {
                block_html
            } else {
                format!(
                    "<div class='step-msg'>{}</div>{}{}",
                    escape_html(&st.message),
                    detail_html,
                    block_html
                )
            };
            steps_rows.push_str(&format!(
                "<tr class='step-row step-{lv_cls}'>
                  <td class='mono ts-cell'><span class='ts-rel'>+{rel:.3}s</span><span class='ts-abs'>{abs}</span></td>
                  <td class='mono ident-cell'>{ident}</td>
                  <td class='desc-cell'><div style='padding-left:{indent_px}px'>{msg_html}</div></td>
                  <td class='cell-{lv_cls} res-cell'><span class='badge {lv_cls}'>{lv_lbl}</span></td>
                </tr>",
                lv_cls = lv_cls,
                rel = st.elapsed_ms as f64 / 1000.0,
                abs = format_time_hms_ms(st.timestamp_ms),
                ident = escape_html(st.ident.as_deref().unwrap_or("")),
                indent_px = indent_px,
                msg_html = msg_html,
                lv_lbl = lv_lbl
            ));
        }
        if steps_rows.is_empty() {
            steps_rows.push_str(&format!(
                "<tr><td colspan='4' class='muted'>{}</td></tr>",
                escape_html(labels.lbl_no_steps)
            ));
        }

        let start_str = c
            .started_at_ms
            .map(format_epoch_ms)
            .unwrap_or_else(|| "—".to_string());
        let end_str = c
            .finished_at_ms
            .map(format_epoch_ms)
            .unwrap_or_else(|| "—".to_string());

        format!(
            r#"<details id="{anchor}" class="case-card {v_cls}" data-verdict="{v_cls}" data-search="{skey}" {open}>
  <summary>
    <span class="case-num mono">{num}</span>
    <span class="case-id mono">{cid}</span>
    <span class="case-title">{name}</span>
    <span class="case-runtime mono">{dur:.3} s</span>
    <span class="badge {v_cls}">{v_ico} {v_lbl}</span>
  </summary>
  <div class="case-body">
    <div class="case-meta-grid">
      <div><strong>{col_group}:</strong> {grp}</div>
      <div><strong>{lbl_started}:</strong> <span class="mono">{start_str}</span></div>
      <div><strong>{lbl_finished}:</strong> <span class="mono">{end_str}</span></div>
      <div><strong>Summary:</strong> {summary}</div>
    </div>
    {pills}
    {desc_block}
    {err_block}
    <table class="step-table">
      <thead>
        <tr>
          <th style="width:118px">{col_ts}</th>
          <th style="width:68px">{col_ident}</th>
          <th>{col_desc}</th>
          <th style="width:82px">{col_res}</th>
        </tr>
      </thead>
      <tbody>{steps_rows}</tbody>
    </table>
  </div>
</details>"#,
            anchor = anchor,
            v_cls = v_cls,
            skey = escape_html(&skey),
            open = if c.verdict == TestCaseVerdict::Failed { "open" } else { "" },
            num = escape_html(num),
            cid = escape_html(&c.case_id),
            name = escape_html(&c.name),
            dur = c.runtime_ms as f64 / 1000.0,
            v_ico = v_ico,
            v_lbl = v_lbl,
            col_group = escape_html(labels.col_group),
            grp = group_str,
            lbl_started = escape_html(labels.lbl_started),
            start_str = start_str,
            lbl_finished = escape_html(labels.lbl_finished),
            end_str = end_str,
            summary = escape_html(&c.summary),
            pills = if meta_pills.is_empty() {
                String::new()
            } else {
                format!("<div class='meta-pills'>{}</div>", meta_pills)
            },
            desc_block = desc_block,
            err_block = err_block,
            col_ts = escape_html(labels.col_timestamp),
            col_ident = escape_html(labels.col_step_ident),
            col_desc = escape_html(labels.col_description),
            col_res = escape_html(labels.col_result),
            steps_rows = steps_rows
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn render_detail_nodes(
        nodes: &[TestTreeNode],
        cases: &HashMap<String, TestCaseRuntime>,
        steps_by_case: &HashMap<&str, Vec<&TestStepEvent>>,
        labels: &ReportLabels,
        prefix: &str,
        embed_images: bool,
        project_root: &Path,
        assets_dir: Option<&Path>,
        assets_rel_prefix: &str,
        img_counter: &mut usize,
        out: &mut String,
    ) {
        for (idx, n) in nodes.iter().enumerate() {
            let num = if prefix.is_empty() {
                format!("4.{}", idx + 1)
            } else {
                format!("{}.{}", prefix, idx + 1)
            };
            if n.kind == TestNodeKind::Group {
                let v = rollup_node_verdict(n, cases);
                let (v_cls, v_ico, v_lbl) = verdict_meta(v, labels);
                let desc = if n.description.trim().is_empty() {
                    String::new()
                } else {
                    format!("<div class='group-desc'>{}</div>", escape_html(&n.description))
                };
                out.push_str(&format!(
                    "<section class='group-section' data-group-id='{gid}'><div class='group-hdr'><span class='group-num mono'>{num}</span><span class='group-title'>{name}</span><span class='badge {v_cls}'>{v_ico} {v_lbl}</span></div>{desc}<div class='group-children'>",
                    gid = escape_html(&n.id),
                    num = num,
                    name = escape_html(&n.name),
                    v_cls = v_cls,
                    v_ico = v_ico,
                    v_lbl = v_lbl,
                    desc = desc
                ));
                render_detail_nodes(
                    &n.children,
                    cases,
                    steps_by_case,
                    labels,
                    &num,
                    embed_images,
                    project_root,
                    assets_dir,
                    assets_rel_prefix,
                    img_counter,
                    out,
                );
                out.push_str("</div></section>");
            } else if let Some(c) = cases.get(&n.id) {
                let sts = steps_by_case
                    .get(c.case_id.as_str())
                    .map(|v| v.as_slice())
                    .unwrap_or(&[]);
                out.push_str(&render_case_card(
                    c,
                    &num,
                    sts,
                    labels,
                    embed_images,
                    project_root,
                    assets_dir,
                    assets_rel_prefix,
                    img_counter,
                ));
            }
        }
    }

    render_detail_nodes(
        &tree,
        &snap.cases,
        &steps_by_case,
        &labels,
        "",
        cfg.embed_images,
        project_root,
        assets_dir,
        assets_rel_prefix,
        &mut img_counter,
        &mut details_html,
    );

    let generated_at = format_epoch_ms(chrono::Utc::now().timestamp_millis().max(0) as u64);
    let header_note = cfg
        .header_text
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("<div class='banner-note'>{}</div>", escape_html(s)))
        .unwrap_or_default();
    let footer_note = cfg
        .footer_text
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(|s| format!("<span class='footer-custom'>{}</span>", escape_html(s)))
        .unwrap_or_default();

    let mut full_css = BASE_CSS.to_string();
    if let Some(css_path) = cfg.custom_css_path.as_deref().filter(|s| !s.trim().is_empty()) {
        let p = resolve_report_asset_path(project_root, css_path);
        if let Ok(extra_css) = std::fs::read_to_string(&p) {
            full_css.push_str("\n/* Custom CSS */\n");
            full_css.push_str(&extra_css);
        }
    }

    let body_html = format!(
        r##"<div class="layout {theme_cls}">
  <aside class="sidebar" id="sidebar">
    <div class="sb-top">
      <div class="sb-brand">CanX {rep_title}</div>
      <div class="sb-controls">
        <input id="filterInput" class="sb-input" type="text" placeholder="{filter_ph}" oninput="applyFilters()" />
        <div class="sb-btn-row">
          <button id="btnFailOnly" class="sb-btn" onclick="toggleFailOnly()">{lbl_fail_only}</button>
          <button class="sb-btn" onclick="setAllDetails(true)">{lbl_expand}</button>
          <button class="sb-btn" onclick="setAllDetails(false)">{lbl_collapse}</button>
        </div>
        <button class="sb-btn sb-btn-print" onclick="window.print()">{lbl_print}</button>
      </div>
    </div>
    <nav class="sb-nav">
      <a class="nav-sec" href="#sec-overview">{nav_ov}</a>
      <a class="nav-sec" href="#sec-stats">{nav_st}</a>
      <a class="nav-sec" href="#sec-cases">{nav_co}</a>
      <a class="nav-sec" href="#sec-details">{nav_dt}</a>
      <div class="nav-divider"></div>
      <div id="navTree">{nav_tree}</div>
    </nav>
  </aside>

  <main class="main">
    <header class="banner">
      <div class="banner-left">
        {logo_html}
        <div>
          <h1>{title}</h1>
          <div class="banner-meta">{lbl_proj}: <strong>{proj}</strong> | {lbl_script}: <span class="mono">{script}</span> | {lbl_time}: <strong class="mono">{elapsed:.3} s</strong></div>
          {header_note}
        </div>
      </div>
      <div class="overall-box {overall_cls}">{overall_text}</div>
    </header>

    <section id="sec-overview" class="report-sec">
      <h2 class="sec-title">{sec_ov}</h2>
      <div class="info-grid">
        <div class="info-card">
          <div class="info-card-hdr">{sec_setup}</div>
          {setup_html}
        </div>
        <div class="info-card">
          <div class="info-card-hdr">{sec_sut}</div>
          {sut_html}
        </div>
        <div class="info-card">
          <div class="info-card-hdr">{sec_eng}</div>
          {eng_html}
        </div>
        {refs_html}
      </div>
    </section>

    <section id="sec-stats" class="report-sec">
      <h2 class="sec-title">{sec_st}</h2>
      <div class="stats-panel">
        <div class="donut-box">{donut_svg}</div>
        <div class="stats-right">
          {stacked_bar}
          <div class="kpi-grid">
            <div class="kpi"><div class="kpi-lbl">{lbl_sel}</div><div class="kpi-val">{total_cases}</div></div>
            <div class="kpi"><div class="kpi-lbl">{lbl_exec}</div><div class="kpi-val">{executed}</div></div>
            <div class="kpi kpi-pass"><div class="kpi-lbl">{lbl_pass}</div><div class="kpi-val">{passed}</div></div>
            <div class="kpi kpi-fail"><div class="kpi-lbl">{lbl_fail}</div><div class="kpi-val">{failed}</div></div>
            <div class="kpi kpi-warn"><div class="kpi-lbl">{lbl_abort}</div><div class="kpi-val">{aborted}</div></div>
            <div class="kpi"><div class="kpi-lbl">{lbl_rate}</div><div class="kpi-val">{pass_rate:.1}%</div></div>
          </div>
        </div>
      </div>
      <h3 class="sub-sec-title">{sec_grp}</h3>
      <table class="rich-table">
        <thead>
          <tr><th>{col_group}</th><th>Total</th><th>{lbl_pass}</th><th>{lbl_fail}</th><th>{lbl_abort}</th><th>{lbl_rate}</th><th>{col_dur}</th></tr>
        </thead>
        <tbody>{group_stats_rows}</tbody>
      </table>
    </section>

    <section id="sec-cases" class="report-sec">
      <h2 class="sec-title">{sec_co}</h2>
      <table class="rich-table overview-table">
        <thead>
          <tr>
            <th style="width:42px">#</th>
            <th style="width:120px">{col_ident}</th>
            <th style="width:200px">{col_group}</th>
            <th>{col_name}</th>
            <th style="width:150px">{col_reqs}</th>
            <th style="width:90px">{col_dur}</th>
            <th style="width:108px">{col_res}</th>
          </tr>
        </thead>
        <tbody>{overview_rows}</tbody>
      </table>
    </section>

    <section id="sec-details" class="report-sec">
      <h2 class="sec-title">{sec_dt}</h2>
      {details_html}
    </section>

    <footer class="report-footer">
      <span>{lbl_gen}: <span class="mono">{generated_at}</span> — CanX Automation Test Module</span>
      {footer_note}
    </footer>
  </main>
</div>
<div id="lightbox" class="lightbox" onclick="closeLightbox()" style="display:none">
  <img id="lightboxImg" src="" alt=""/>
  <div id="lightboxCap"></div>
</div>"##,
        theme_cls = theme_cls,
        rep_title = escape_html(labels.report_title),
        filter_ph = escape_html(labels.filter_placeholder),
        lbl_fail_only = escape_html(labels.failed_only),
        lbl_expand = escape_html(labels.expand_all),
        lbl_collapse = escape_html(labels.collapse_all),
        lbl_print = escape_html(labels.print_pdf),
        nav_ov = escape_html(labels.nav_overview),
        nav_st = escape_html(labels.nav_statistics),
        nav_co = escape_html(labels.nav_case_overview),
        nav_dt = escape_html(labels.nav_details),
        nav_tree = nav_tree_html,
        logo_html = logo_html,
        title = escape_html(effective_title),
        lbl_proj = escape_html(labels.lbl_project),
        proj = escape_html(project_name),
        lbl_script = escape_html(labels.lbl_script),
        script = escape_html(&snap.script_path),
        lbl_time = escape_html(labels.lbl_total_time),
        elapsed = snap.elapsed_ms as f64 / 1000.0,
        header_note = header_note,
        overall_cls = overall_cls,
        overall_text = escape_html(&overall_text),
        sec_ov = escape_html(labels.sec_overview),
        sec_setup = escape_html(labels.sec_setup),
        setup_html = setup_html,
        sec_sut = escape_html(labels.sec_sut),
        sut_html = sut_html,
        sec_eng = escape_html(labels.sec_engineer),
        eng_html = eng_html,
        refs_html = refs_html,
        sec_st = escape_html(labels.sec_statistics),
        donut_svg = donut_svg,
        stacked_bar = stacked_bar,
        lbl_sel = escape_html(labels.lbl_selected),
        total_cases = total_cases,
        lbl_exec = escape_html(labels.lbl_executed),
        executed = snap.executed_count,
        lbl_pass = escape_html(labels.lbl_passed),
        passed = snap.passed_count,
        lbl_fail = escape_html(labels.lbl_failed),
        failed = snap.failed_count,
        lbl_abort = escape_html(labels.lbl_aborted),
        aborted = snap.aborted_count,
        lbl_rate = escape_html(labels.lbl_pass_rate),
        pass_rate = pass_rate,
        sec_grp = escape_html(labels.sec_group_stats),
        col_group = escape_html(labels.col_group),
        col_dur = escape_html(labels.col_duration),
        group_stats_rows = group_stats_rows,
        sec_co = escape_html(labels.sec_case_overview),
        col_ident = escape_html(labels.col_ident),
        col_name = escape_html(labels.col_name),
        col_reqs = escape_html(labels.col_reqs),
        col_res = escape_html(labels.col_result),
        overview_rows = overview_rows,
        sec_dt = escape_html(labels.sec_details),
        details_html = details_html,
        lbl_gen = escape_html(labels.lbl_generated),
        generated_at = generated_at,
        footer_note = footer_note
    );

    if let Some(tpl_path) = cfg
        .custom_template_path
        .as_deref()
        .filter(|s| !s.trim().is_empty())
    {
        let p = resolve_report_asset_path(project_root, tpl_path);
        if let Ok(tpl) = std::fs::read_to_string(&p) {
            let data_json = serde_json::to_string(snap).unwrap_or_else(|_| "{}".to_string());
            return tpl
                .replace("{{REPORT_TITLE}}", &escape_html(effective_title))
                .replace("{{OVERALL_VERDICT}}", &escape_html(&overall_text))
                .replace("{{REPORT_STYLES}}", &full_css)
                .replace("{{REPORT_HTML_BODY}}", &body_html)
                .replace("{{REPORT_DATA_JSON}}", &data_json)
                .replace("{{GENERATED_AT}}", &generated_at);
        }
    }

    format!(
        r#"<!DOCTYPE html>
<html lang="{lang}">
<head>
<meta charset="UTF-8"/>
<meta name="viewport" content="width=device-width, initial-scale=1.0"/>
<title>CanX {rep_title} — {title}</title>
<style>{css}</style>
</head>
<body>
{body}
<script>{js}</script>
</body>
</html>"#,
        lang = if cfg.language.eq_ignore_ascii_case("zh") {
            "zh-CN"
        } else {
            "en"
        },
        rep_title = escape_html(labels.report_title),
        title = escape_html(effective_title),
        css = full_css,
        body = body_html,
        js = BASE_JS
    )
}

// ============================================================================
// JUnit XML Report Renderer
// ============================================================================

pub fn render_junit_xml_report(snap: &TestRunSnapshot) -> String {
    let mut case_list: Vec<&TestCaseRuntime> = snap.cases.values().collect();
    case_list.sort_by_key(|c| (c.started_at_ms.unwrap_or(u64::MAX), c.case_id.clone()));

    let tests = case_list.len();
    let failures = case_list
        .iter()
        .filter(|c| c.verdict == TestCaseVerdict::Failed)
        .count();
    let errors = case_list
        .iter()
        .filter(|c| c.verdict == TestCaseVerdict::Aborted)
        .count();
    let skipped = case_list
        .iter()
        .filter(|c| matches!(c.verdict, TestCaseVerdict::Skipped | TestCaseVerdict::NotRun))
        .count();
    let total_time = snap.elapsed_ms as f64 / 1000.0;
    let ts = snap
        .started_at_ms
        .map(format_iso8601_ms)
        .unwrap_or_else(|| Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string());

    let mut xml = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuites name="{suite}" tests="{tests}" failures="{failures}" errors="{errors}" skipped="{skipped}" time="{time:.3}">
  <testsuite name="{suite}" tests="{tests}" failures="{failures}" errors="{errors}" skipped="{skipped}" time="{time:.3}" timestamp="{ts}">
"#,
        suite = escape_xml(&snap.suite_name),
        tests = tests,
        failures = failures,
        errors = errors,
        skipped = skipped,
        time = total_time,
        ts = escape_xml(&ts)
    );

    for c in case_list {
        let classname = if c.group_path.is_empty() {
            snap.suite_name.clone()
        } else {
            format!("{}.{}", snap.suite_name, c.group_path.join("."))
        };
        let dur = c.runtime_ms as f64 / 1000.0;
        let case_logs: Vec<String> = snap
            .steps
            .iter()
            .filter(|s| s.case_id == c.case_id)
            .map(|s| {
                format!(
                    "[{:.3}s] [{}] {}",
                    s.elapsed_ms as f64 / 1000.0,
                    s.level.to_uppercase(),
                    s.message
                )
            })
            .collect();

        xml.push_str(&format!(
            "    <testcase classname=\"{cls}\" name=\"{name}\" time=\"{dur:.3}\">\n",
            cls = escape_xml(&classname),
            name = escape_xml(&c.name),
            dur = dur
        ));
        match c.verdict {
            TestCaseVerdict::Failed => {
                let msg = if c.summary.is_empty() {
                    "Test case failed"
                } else {
                    c.summary.as_str()
                };
                let body = c.error.as_deref().unwrap_or(msg);
                xml.push_str(&format!(
                    "      <failure message=\"{msg}\">{body}</failure>\n",
                    msg = escape_xml(msg),
                    body = escape_xml(body)
                ));
            }
            TestCaseVerdict::Aborted => {
                xml.push_str(&format!(
                    "      <error message=\"{msg}\">{msg}</error>\n",
                    msg = escape_xml(&c.summary)
                ));
            }
            TestCaseVerdict::Skipped | TestCaseVerdict::NotRun => {
                xml.push_str("      <skipped/>\n");
            }
            _ => {}
        }
        if !case_logs.is_empty() {
            xml.push_str(&format!(
                "      <system-out>{}</system-out>\n",
                escape_xml(&case_logs.join("\n"))
            ));
        }
        xml.push_str("    </testcase>\n");
    }

    xml.push_str("  </testsuite>\n</testsuites>\n");
    xml
}

// ============================================================================
// File Writer Entrypoint
// ============================================================================

pub fn write_test_report_file(
    project_name: &str,
    project_root: &Path,
    snap: &TestRunSnapshot,
    cfg: &TestReportConfig,
    format: &str,
    output_path: &Path,
) -> Result<PathBuf, String> {
    if let Some(parent) = output_path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    match format.to_ascii_lowercase().as_str() {
        "json" => {
            let text = serde_json::to_string_pretty(snap).map_err(|e| e.to_string())?;
            std::fs::write(output_path, text).map_err(|e| e.to_string())?;
        }
        "junit_xml" | "junit" | "xml" => {
            let xml = render_junit_xml_report(snap);
            std::fs::write(output_path, xml).map_err(|e| e.to_string())?;
        }
        "html" => {
            let stem = output_path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("report");
            let assets_folder_name = format!("{}_assets", stem);
            let assets_dir = if !cfg.embed_images {
                output_path.parent().map(|p| p.join(&assets_folder_name))
            } else {
                None
            };
            let html = render_html_report(
                project_name,
                snap,
                cfg,
                project_root,
                assets_dir.as_deref(),
                &assets_folder_name,
            );
            std::fs::write(output_path, html).map_err(|e| e.to_string())?;
        }
        other => return Err(format!("Unsupported report format: {}", other)),
    }
    Ok(output_path.to_path_buf())
}

// ============================================================================
// Embedded Industrial Classic Stylesheet & Interactive JS
// ============================================================================

const BASE_CSS: &str = r#"
:root {
  --canx-navy: #1f4e79;
  --canx-navy-dark: #16395a;
  --canx-steel: #dfe8f2;
  --canx-hdr: #e8eef5;
  --canx-border: #c8d2dc;
  --canx-bg: #eef2f6;
  --canx-surface: #ffffff;
  --pass-fg: #1b5e20;
  --pass-bg: #d7f5d9;
  --pass-bd: #2e7d32;
  --fail-fg: #b71c1c;
  --fail-bg: #fadbd8;
  --fail-bd: #c62828;
  --warn-fg: #8d4e00;
  --warn-bg: #fef3c7;
  --warn-bd: #d97706;
  --info-fg: #475569;
  --info-bg: #f1f5f9;
  --info-bd: #94a3b8;
  --mono: Consolas, "Cascadia Code", "Courier New", monospace;
}
* { box-sizing: border-box; }
html, body { margin: 0; padding: 0; font-family: "Segoe UI", "Microsoft YaHei UI", Arial, sans-serif; font-size: 13px; color: #1a222c; background: var(--canx-bg); }
.mono { font-family: var(--mono); }
.muted { color: #5f6c7b; }
.right { text-align: right; }
.layout { display: grid; grid-template-columns: 290px 1fr; min-height: 100vh; }
.theme-compact { font-size: 12px; }
.theme-compact .report-sec { padding: 10px 14px; }
.theme-compact .step-table td, .theme-compact .rich-table td { padding: 3px 6px; }
.theme-modern { --canx-navy: #0f4c81; --canx-steel: #edf3f9; --canx-bg: #f4f7fb; }

/* Sidebar */
.sidebar { background: #f8fafc; border-right: 1px solid #aebbc9; position: sticky; top: 0; height: 100vh; display: flex; flex-direction: column; overflow: hidden; }
.sb-top { padding: 10px 10px 8px; border-bottom: 1px solid var(--canx-border); background: linear-gradient(180deg, #f2f6fa 0%, #e4ecf5 100%); }
.sb-brand { font-weight: 700; font-size: 13px; color: var(--canx-navy); margin-bottom: 6px; }
.sb-input { width: 100%; padding: 5px 7px; border: 1px solid #9db0c4; border-radius: 2px; font-size: 12px; background: #fff; margin-bottom: 6px; }
.sb-btn-row { display: flex; gap: 4px; margin-bottom: 5px; }
.sb-btn { flex: 1; padding: 4px 5px; font-size: 11px; border: 1px solid #9db0c4; border-radius: 2px; background: #fff; color: #1f2937; cursor: pointer; }
.sb-btn:hover { background: #e8f1fb; }
.sb-btn.active { background: var(--fail-bd); color: #fff; border-color: var(--fail-bd); }
.sb-btn-print { width: 100%; background: var(--canx-navy); color: #fff; border-color: var(--canx-navy-dark); font-weight: 600; }
.sb-btn-print:hover { background: var(--canx-navy-dark); }
.sb-nav { flex: 1; overflow-y: auto; padding: 6px 6px 20px; }
.nav-sec { display: block; padding: 5px 8px; color: var(--canx-navy); text-decoration: none; font-weight: 600; border-radius: 2px; font-size: 12px; }
.nav-sec:hover { background: #dfe8f2; }
.nav-divider { height: 1px; background: var(--canx-border); margin: 6px 4px; }
.nav-group-hdr { display: flex; align-items: center; gap: 5px; padding: 4px 6px; font-weight: 600; font-size: 12px; color: #243447; }
.nav-group-children { padding-left: 12px; border-left: 1px dotted #b8c6d6; margin-left: 10px; }
.nav-case { display: flex; align-items: center; gap: 5px; padding: 3px 6px; text-decoration: none; color: #1f2937; border-radius: 2px; font-size: 11.5px; }
.nav-case:hover { background: #dce8f5; }
.nav-case.active { background: #1f4e79; color: #fff; }
.nav-ico { display: inline-flex; width: 14px; justify-content: center; font-weight: 700; flex-shrink: 0; }
.nav-ico.pass { color: var(--pass-bd); }
.nav-ico.fail { color: var(--fail-bd); }
.nav-ico.warn { color: var(--warn-bd); }
.nav-ico.neutral { color: #64748b; }
.nav-case.active .nav-ico { color: #fff; }
.nav-num { color: #64748b; font-family: var(--mono); font-size: 10.5px; flex-shrink: 0; }
.nav-case.active .nav-num { color: #d6e4f2; }
.nav-txt { overflow: hidden; text-overflow: ellipsis; white-space: nowrap; }

/* Main Content */
.main { min-width: 0; padding: 14px 18px 28px; }
.banner { background: linear-gradient(180deg, #f7f9fc 0%, #e1eaf3 100%); border: 1px solid #9db0c4; border-bottom: 4px solid var(--canx-navy); padding: 14px 18px; display: flex; justify-content: space-between; align-items: center; gap: 14px; margin-bottom: 14px; }
.banner-left { display: flex; align-items: center; gap: 14px; min-width: 0; }
.banner-logo { max-height: 44px; max-width: 140px; object-fit: contain; }
.banner h1 { margin: 0 0 4px; font-size: 20px; color: #12263a; }
.banner-meta { font-size: 12px; color: #3c4d60; }
.banner-note { margin-top: 4px; font-size: 11.5px; color: var(--canx-navy); font-weight: 600; }
.overall-box { padding: 10px 22px; font-size: 16px; font-weight: 800; font-family: var(--mono); border-radius: 3px; letter-spacing: 0.5px; border: 2px solid transparent; flex-shrink: 0; }
.overall-box.pass { background: var(--pass-bg); color: var(--pass-fg); border-color: var(--pass-bd); }
.overall-box.fail { background: var(--fail-bg); color: var(--fail-fg); border-color: var(--fail-bd); }
.overall-box.warn { background: var(--warn-bg); color: var(--warn-fg); border-color: var(--warn-bd); }
.overall-box.neutral { background: var(--info-bg); color: var(--info-fg); border-color: var(--info-bd); }

.report-sec { background: var(--canx-surface); border: 1px solid var(--canx-border); margin-bottom: 14px; padding: 14px 16px; }
.sec-title { margin: -14px -16px 12px; padding: 8px 14px; background: var(--canx-steel); border-left: 4px solid var(--canx-navy); border-bottom: 1px solid var(--canx-border); font-size: 14.5px; font-weight: 700; color: #12263a; }
.sub-sec-title { margin: 14px 0 6px; font-size: 12.5px; color: var(--canx-navy); }

/* Info Grid */
.info-grid { display: grid; grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 10px; }
.info-card { border: 1px solid var(--canx-border); background: #fbfcfe; }
.info-card-full { grid-column: 1 / -1; }
.info-card-hdr { background: var(--canx-hdr); border-bottom: 1px solid var(--canx-border); padding: 5px 9px; font-weight: 700; font-size: 12px; color: var(--canx-navy); }
.info-table { width: 100%; border-collapse: collapse; font-size: 12px; }
.info-table th, .info-table td { border-top: 1px solid #e2e8f0; padding: 4px 8px; text-align: left; vertical-align: top; }
.info-table th { width: 38%; background: #f4f7fa; color: #334155; font-weight: 600; }
.empty-info { padding: 8px; color: #64748b; font-style: italic; font-size: 11.5px; }
.refs-list { margin: 6px 0; padding-left: 22px; font-size: 12px; }
.refs-list li { margin-bottom: 3px; }

/* Statistics */
.stats-panel { display: flex; align-items: center; gap: 18px; }
.donut-box { flex-shrink: 0; }
.donut-pct { font-size: 22px; font-weight: 800; fill: #12263a; font-family: var(--mono); }
.donut-sub { font-size: 10.5px; fill: #5f6c7b; }
.stats-right { flex: 1; min-width: 0; }
.stacked-bar { display: flex; height: 14px; border: 1px solid #b5c3d1; background: #e8eef5; overflow: hidden; margin-bottom: 10px; border-radius: 2px; }
.sb-pass { background: var(--pass-bd); }
.sb-fail { background: var(--fail-bd); }
.sb-warn { background: var(--warn-bd); }
.sb-skip { background: #64748b; }
.kpi-grid { display: grid; grid-template-columns: repeat(6, minmax(0, 1fr)); gap: 8px; }
.kpi { border: 1px solid var(--canx-border); background: #f8fafc; padding: 8px 10px; text-align: center; }
.kpi-pass { border-top: 3px solid var(--pass-bd); }
.kpi-fail { border-top: 3px solid var(--fail-bd); }
.kpi-warn { border-top: 3px solid var(--warn-bd); }
.kpi-lbl { font-size: 10.5px; color: #5f6c7b; text-transform: uppercase; font-weight: 600; }
.kpi-val { font-size: 18px; font-weight: 800; font-family: var(--mono); margin-top: 2px; }

/* Tables & Badges */
.rich-table, .kv-table, .step-table { width: 100%; border-collapse: collapse; font-size: 12px; }
.rich-table th, .rich-table td, .kv-table th, .kv-table td, .step-table th, .step-table td { border: 1px solid var(--canx-border); padding: 5px 8px; text-align: left; vertical-align: top; }
.rich-table thead th, .step-table thead th { background: var(--canx-hdr); color: #1e293b; font-weight: 700; }
.rich-table tbody tr:nth-child(even) { background: #f9fbfd; }
.overview-table tbody tr { cursor: pointer; }
.overview-table tbody tr:hover { background: #e8f1fb !important; }
.badge { display: inline-block; padding: 1px 7px; border-radius: 2px; font-size: 10.5px; font-weight: 700; font-family: var(--mono); white-space: nowrap; }
.badge.pass { background: var(--pass-bg); color: var(--pass-fg); border: 1px solid var(--pass-bd); }
.badge.fail { background: var(--fail-bg); color: var(--fail-fg); border: 1px solid var(--fail-bd); }
.badge.warn { background: var(--warn-bg); color: var(--warn-fg); border: 1px solid var(--warn-bd); }
.badge.step { background: #e3edf8; color: var(--canx-navy); border: 1px solid #9db6d2; }
.badge.neutral, .badge.run { background: var(--info-bg); color: var(--info-fg); border: 1px solid var(--info-bd); }
.cell-pass { background: #eaf9eb !important; }
.cell-fail { background: #fdecec !important; }
.cell-warn { background: #fff7e0 !important; }
.txt-pass { color: var(--pass-fg); font-weight: 700; }
.txt-fail { color: var(--fail-fg); font-weight: 700; }
.txt-warn { color: var(--warn-fg); font-weight: 700; }
.req-pill { display: inline-block; padding: 1px 5px; margin: 1px 2px 1px 0; font-size: 10.5px; font-family: var(--mono); background: #e6f0fa; color: #1f4e79; border: 1px solid #9ebbd9; border-radius: 2px; text-decoration: none; }
.tag-pill { display: inline-block; padding: 1px 5px; margin: 1px 2px 1px 0; font-size: 10.5px; background: #f1f5f9; color: #475569; border: 1px solid #cbd5e1; border-radius: 2px; }

/* Details Section */
.group-section { margin-bottom: 10px; border: 1px solid #b5c3d1; background: #fff; }
.group-hdr { display: flex; align-items: center; gap: 8px; padding: 6px 10px; background: #e6edf5; border-bottom: 1px solid #b5c3d1; font-weight: 700; }
.group-num { color: var(--canx-navy); font-size: 11.5px; }
.group-title { flex: 1; font-size: 13px; }
.group-desc { padding: 4px 10px; font-size: 11.5px; color: #475569; background: #f7f9fc; border-bottom: 1px solid #e2e8f0; }
.group-children { padding: 8px; }
details.case-card { border: 1px solid var(--canx-border); margin-bottom: 8px; background: #fff; }
details.case-card.pass { border-left: 4px solid var(--pass-bd); }
details.case-card.fail { border-left: 4px solid var(--fail-bd); }
details.case-card.warn { border-left: 4px solid var(--warn-bd); }
details.case-card summary { list-style: none; cursor: pointer; display: grid; grid-template-columns: 52px 120px 1fr 84px 96px; gap: 8px; align-items: center; padding: 6px 10px; background: #f8fafc; }
details.case-card summary::-webkit-details-marker { display: none; }
details.case-card summary:hover { background: #e8f1fb; }
.case-num { color: #64748b; font-size: 11.5px; }
.case-id { color: var(--canx-navy); font-weight: 700; font-size: 11.5px; }
.case-title { font-weight: 600; }
.case-runtime { text-align: right; color: #334155; font-size: 11.5px; }
.case-body { padding: 8px 12px; border-top: 1px solid var(--canx-border); }
.case-meta-grid { display: grid; grid-template-columns: repeat(2, minmax(0, 1fr)); gap: 4px 12px; padding: 6px 8px; background: #f4f7fa; border: 1px solid #dde4ec; font-size: 11.5px; margin-bottom: 8px; }
.meta-pills { margin-bottom: 6px; }
.case-desc { margin-bottom: 8px; font-size: 12px; color: #334155; }
.err-box { background: #fef2f2; border: 1px solid #f5b7b1; padding: 7px 9px; margin-bottom: 8px; overflow-x: auto; }
.err-box pre { margin: 0; font-family: var(--mono); font-size: 11.5px; color: #7f1d1d; white-space: pre-wrap; }
.phase-row td { background: #edf2f8 !important; font-size: 11px; font-weight: 700; color: var(--canx-navy); text-transform: uppercase; letter-spacing: 0.4px; padding: 3px 8px !important; }
.ts-cell { white-space: nowrap; }
.ts-rel { display: block; font-weight: 700; font-size: 11px; color: #1f2937; }
.ts-abs { display: block; font-size: 10px; color: #64748b; }
.ident-cell { color: var(--canx-navy); font-weight: 600; font-size: 11.5px; }
.res-cell { text-align: center; }
.step-msg { font-weight: 500; }
.step-detail { margin: 4px 0 0; font-family: var(--mono); font-size: 11px; background: #f6f8fa; padding: 4px 6px; border: 1px solid #e2e8f0; white-space: pre-wrap; }

/* Rich Content Blocks */
.rich-block { margin-top: 6px; border: 1px solid #c8d2dc; background: #fff; }
.block-title { background: #eef3f8; border-bottom: 1px solid #c8d2dc; padding: 4px 8px; font-weight: 700; font-size: 11.5px; color: var(--canx-navy); }
.lang-tag { float: right; font-weight: 400; font-family: var(--mono); font-size: 10.5px; color: #64748b; }
.code-pre { margin: 0; padding: 7px 9px; font-family: var(--mono); font-size: 11px; background: #f8fafc; overflow-x: auto; white-space: pre-wrap; }
.hex-ann { padding: 4px 8px; font-size: 11px; color: #475569; border-bottom: 1px dashed #cbd5e1; }
.comment-callout { border-left: 3px solid var(--canx-navy); background: #f0f5fb; padding: 5px 9px; font-style: italic; color: #243b53; }
.ext-ref-card { margin-top: 4px; padding: 4px 8px; background: #f8fafc; border: 1px solid #cbd5e1; font-size: 11.5px; }
.img-block { margin: 6px 0 0; padding: 6px; text-align: center; }
.report-img { max-width: 100%; height: auto; cursor: zoom-in; border: 1px solid #d7e0ea; }
.img-block figcaption { margin-top: 4px; font-size: 11px; color: #475569; }
.img-missing { padding: 6px 8px; color: #9a3412; background: #fff7ed; font-size: 11px; }
.chart-wrap { position: relative; padding: 6px 8px 2px; background: #fff; }
.waveform-svg { width: 100%; height: auto; display: block; }
.axis-tick { font-size: 10px; fill: #475569; font-family: var(--mono); }
.axis-lbl { font-size: 11px; fill: #1e293b; font-weight: 600; }
.chart-legend { display: flex; flex-wrap: wrap; gap: 6px 14px; padding: 5px 8px; border-top: 1px solid #e2e8f0; background: #f8fafc; font-size: 11px; }
.chart-leg-item { display: inline-flex; align-items: center; gap: 5px; }
.chart-swatch { width: 10px; height: 10px; display: inline-block; border-radius: 1px; }
.chart-tooltip { position: absolute; pointer-events: none; background: rgba(18, 38, 58, 0.92); color: #fff; padding: 3px 6px; border-radius: 2px; font-family: var(--mono); font-size: 10.5px; white-space: nowrap; }
.table-scroll { max-height: 280px; overflow: auto; }
.trace-block summary { cursor: pointer; }
.custom-html-block { padding: 6px 8px; }
.report-footer { display: flex; justify-content: space-between; font-size: 11px; color: #5f6c7b; padding: 6px 4px; }
.hidden { display: none !important; }

/* Lightbox */
.lightbox { position: fixed; inset: 0; background: rgba(10, 18, 28, 0.85); display: flex; flex-direction: column; align-items: center; justify-content: center; z-index: 9999; padding: 24px; cursor: zoom-out; }
.lightbox img { max-width: 94vw; max-height: 86vh; background: #fff; padding: 4px; border-radius: 2px; }
#lightboxCap { margin-top: 10px; color: #f1f5f9; font-size: 13px; }

/* Print / PDF */
@media print {
  .sidebar, .lightbox { display: none !important; }
  .layout { display: block; }
  .main { padding: 0; }
  .report-sec, details.case-card, .rich-block { break-inside: avoid; }
  details.case-card { border-left-width: 3px; }
}
"#;

const BASE_JS: &str = r#"
let failOnly = false;

function jumpToCase(anchor) {
  const el = document.getElementById(anchor);
  if (el && el.tagName === 'DETAILS') {
    el.open = true;
    el.scrollIntoView({ behavior: 'smooth', block: 'start' });
  }
  document.querySelectorAll('.nav-case').forEach(a => {
    a.classList.toggle('active', a.getAttribute('data-case-id') === anchor);
  });
}

function toggleFailOnly() {
  failOnly = !failOnly;
  const btn = document.getElementById('btnFailOnly');
  if (btn) btn.classList.toggle('active', failOnly);
  applyFilters();
}

function applyFilters() {
  const q = (document.getElementById('filterInput')?.value || '').trim().toLowerCase();
  const match = (el) => {
    const verdict = el.getAttribute('data-verdict') || '';
    const text = el.getAttribute('data-search') || '';
    if (failOnly && verdict !== 'fail') return false;
    if (q && !text.includes(q)) return false;
    return true;
  };
  document.querySelectorAll('.nav-case, .ov-row, details.case-card').forEach(el => {
    el.classList.toggle('hidden', !match(el));
  });
}

function setAllDetails(open) {
  document.querySelectorAll('details.case-card, details.trace-block').forEach(d => {
    d.open = open;
  });
}

function openLightbox(src, cap) {
  const lb = document.getElementById('lightbox');
  const img = document.getElementById('lightboxImg');
  const capEl = document.getElementById('lightboxCap');
  if (!lb || !img) return;
  img.src = src;
  if (capEl) capEl.textContent = cap || '';
  lb.style.display = 'flex';
}

function closeLightbox() {
  const lb = document.getElementById('lightbox');
  if (lb) lb.style.display = 'none';
}

window.addEventListener('beforeprint', () => setAllDetails(true));

document.querySelectorAll('.chart-wrap').forEach(wrap => {
  const svg = wrap.querySelector('.waveform-svg');
  const xhair = wrap.querySelector('.chart-xhair');
  const tip = wrap.querySelector('.chart-tooltip');
  if (!svg || !xhair || !tip) return;
  const minX = parseFloat(wrap.dataset.minX);
  const maxX = parseFloat(wrap.dataset.maxX);
  const minY = parseFloat(wrap.dataset.minY);
  const maxY = parseFloat(wrap.dataset.maxY);
  const padL = parseFloat(wrap.dataset.padL);
  const padR = parseFloat(wrap.dataset.padR);
  const padT = parseFloat(wrap.dataset.padT);
  const padB = parseFloat(wrap.dataset.padB);
  const w = parseFloat(wrap.dataset.w);
  const h = parseFloat(wrap.dataset.h);
  const plotW = w - padL - padR;
  const plotH = h - padT - padB;

  svg.addEventListener('mousemove', (ev) => {
    const rect = svg.getBoundingClientRect();
    const sx = ((ev.clientX - rect.left) / rect.width) * w;
    const sy = ((ev.clientY - rect.top) / rect.height) * h;
    if (sx < padL || sx > padL + plotW || sy < padT || sy > padT + plotH) {
      xhair.style.display = 'none';
      tip.style.display = 'none';
      return;
    }
    const tx = minX + ((sx - padL) / plotW) * (maxX - minX);
    const ty = maxY - ((sy - padT) / plotH) * (maxY - minY);
    xhair.setAttribute('x1', sx.toFixed(1));
    xhair.setAttribute('x2', sx.toFixed(1));
    xhair.style.display = 'block';
    tip.textContent = `x=${tx.toFixed(3)}, y=${ty.toFixed(3)}`;
    tip.style.left = Math.min(rect.width - 110, Math.max(8, ev.clientX - rect.left + 12)) + 'px';
    tip.style.top = Math.max(6, ev.clientY - rect.top - 24) + 'px';
    tip.style.display = 'block';
  });
  svg.addEventListener('mouseleave', () => {
    xhair.style.display = 'none';
    tip.style.display = 'none';
  });
});
"#;

// ============================================================================
// Unit Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use canx_pybridge::{ReportCheckRow, ReportExternalRef, ReportRequirement, TestReportMetadata};

    fn sample_snapshot(img_path: Option<String>) -> TestRunSnapshot {
        let mut cases = HashMap::new();
        cases.insert(
            "tc_1".to_string(),
            TestCaseRuntime {
                case_id: "tc_1".to_string(),
                name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                group_path: vec!["BMS".to_string()],
                verdict: TestCaseVerdict::Passed,
                runtime_ms: 1200,
                summary: "PASS".to_string(),
                error: None,
                started_at_ms: Some(1_700_000_000_000),
                finished_at_ms: Some(1_700_000_001_200),
                description: "Verify SOC response".to_string(),
                req_ids: vec!["REQ-001".to_string()],
                tags: vec!["smoke".to_string()],
                requirements: vec![ReportRequirement {
                    id: "REQ-002".to_string(),
                    title: "Voltage Range".to_string(),
                    url: Some("https://example.com/req/2".to_string()),
                }],
                comments: vec!["All nominal".to_string()],
            },
        );
        cases.insert(
            "tc_2".to_string(),
            TestCaseRuntime {
                case_id: "tc_2".to_string(),
                name: "PT_MCU_ECUTEST_002 - OverTorque".to_string(),
                group_path: vec!["MCU".to_string()],
                verdict: TestCaseVerdict::Failed,
                runtime_ms: 850,
                summary: "FAIL: Torque too low".to_string(),
                error: Some("AssertionError: 110 < 150".to_string()),
                started_at_ms: Some(1_700_000_001_300),
                finished_at_ms: Some(1_700_000_002_150),
                description: "Verify high torque".to_string(),
                req_ids: vec!["REQ-MCU-10".to_string()],
                tags: vec!["regression".to_string()],
                requirements: Vec::new(),
                comments: Vec::new(),
            },
        );

        let steps = vec![
            TestStepEvent {
                timestamp_ms: 1_700_000_000_100,
                elapsed_ms: 100,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "step".to_string(),
                message: "Init table".to_string(),
                detail: None,
                ident: Some("1.1".to_string()),
                phase: Some("before_all".to_string()),
                indent: 0,
                block: Some(ReportBlock::Table {
                    title: "Signal Matrix".to_string(),
                    headers: vec!["Signal".to_string(), "Value".to_string()],
                    rows: vec![vec!["PackSOC".to_string(), "80.0".to_string()]],
                    cell_styles: HashMap::from([("0,1".to_string(), "pass".to_string())]),
                    status: Some("pass".to_string()),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_200,
                elapsed_ms: 200,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "KV Params".to_string(),
                detail: None,
                ident: Some("1.2".to_string()),
                phase: Some("body".to_string()),
                indent: 1,
                block: Some(ReportBlock::KvTable {
                    title: "Bench Params".to_string(),
                    items: vec![ReportKeyValue {
                        key: "Voltage".to_string(),
                        value: "400V".to_string(),
                    }],
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_300,
                elapsed_ms: 300,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "pass".to_string(),
                message: "Check Matrix".to_string(),
                detail: None,
                ident: Some("1.3".to_string()),
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::CheckTable {
                    title: "Limit Checks".to_string(),
                    rows: vec![ReportCheckRow {
                        name: "PackVoltage".to_string(),
                        expected: "400".to_string(),
                        actual: "399.5".to_string(),
                        tolerance: Some("±2".to_string()),
                        unit: "V".to_string(),
                        verdict: "pass".to_string(),
                    }],
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_400,
                elapsed_ms: 400,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "Waveform".to_string(),
                detail: None,
                ident: Some("1.4".to_string()),
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::Chart {
                    title: "SOC Trend".to_string(),
                    x_label: "Time (s)".to_string(),
                    y_label: "%".to_string(),
                    series: vec![ReportChartSeries {
                        name: "PackSOC".to_string(),
                        unit: "%".to_string(),
                        color: None,
                        points: vec![[0.0, 80.0], [1.0, 50.0], [2.0, 12.0]],
                    }],
                    thresholds: vec![ReportChartThreshold {
                        value: 15.0,
                        label: "Critical".to_string(),
                        color: None,
                    }],
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_500,
                elapsed_ms: 500,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "Image".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::Image {
                    caption: "Scope Shot".to_string(),
                    path: img_path,
                    data_uri: None,
                    width: Some("300px".to_string()),
                    height: None,
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_600,
                elapsed_ms: 600,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "Hex".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::HexDump {
                    title: "UDS Response".to_string(),
                    data: vec![0x62, 0xF1, 0x90, 0x41, 0x42, 0x43],
                    annotation: "Read DID 0xF190".to_string(),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_700,
                elapsed_ms: 700,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "Code".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::Code {
                    title: "Payload JSON".to_string(),
                    content: r#"{"ok": true}"#.to_string(),
                    lang: "json".to_string(),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_800,
                elapsed_ms: 800,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "Note".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::Comment {
                    text: "Verified against spec".to_string(),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_000_900,
                elapsed_ms: 900,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "ExtRef".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::ExternalRef {
                    title: "Spec PDF".to_string(),
                    url: "https://example.com/spec".to_string(),
                    description: "Rev 2.0".to_string(),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_001_000,
                elapsed_ms: 1000,
                case_id: "tc_1".to_string(),
                case_name: "PT_BMS_ECUTEST_001 - SOC Check".to_string(),
                level: "info".to_string(),
                message: "RawHTML".to_string(),
                detail: None,
                ident: None,
                phase: Some("body".to_string()),
                indent: 0,
                block: Some(ReportBlock::Html {
                    title: "Custom Block".to_string(),
                    html: "<p onclick='alert(1)'>Safe <b>Text</b></p><script>evil()</script>".to_string(),
                }),
            },
            TestStepEvent {
                timestamp_ms: 1_700_000_002_100,
                elapsed_ms: 2100,
                case_id: "tc_2".to_string(),
                case_name: "PT_MCU_ECUTEST_002 - OverTorque".to_string(),
                level: "info".to_string(),
                message: "Auto-captured Trace".to_string(),
                detail: None,
                ident: Some("AUTO".to_string()),
                phase: Some("after_each".to_string()),
                indent: 0,
                block: Some(ReportBlock::TraceSnippet {
                    title: "Recent CAN Trace".to_string(),
                    frames: vec![ReportTraceFrameRow {
                        timestamp_sec: 2.1,
                        bus_id: "Powertrain_FD".to_string(),
                        channel: 1,
                        id: 0x101,
                        is_extended: false,
                        is_fd: true,
                        direction: "rx".to_string(),
                        dlc: 8,
                        data_hex: "01 02 03 04".to_string(),
                        message_name: Some("MCU_Status".to_string()),
                        signals_summary: "MotorTorque=110.0".to_string(),
                    }],
                }),
            },
        ];

        TestRunSnapshot {
            node_id: "tm_1".to_string(),
            run_id: Some("run_1".to_string()),
            suite_name: "Powertrain_ECU_Tester".to_string(),
            script_path: "tests/test_pt.py".to_string(),
            status: TestRunStatus::Completed,
            stop_on_fail: false,
            total_selected: 2,
            executed_count: 2,
            passed_count: 1,
            failed_count: 1,
            aborted_count: 0,
            skipped_count: 0,
            current_case_id: None,
            started_at_ms: Some(1_700_000_000_000),
            finished_at_ms: Some(1_700_000_002_200),
            elapsed_ms: 2200,
            summary: "FAIL: 1 failed, 1 passed".to_string(),
            cases,
            steps,
            tree: Vec::new(),
            report_meta: TestReportMetadata {
                title: None,
                sut_info: vec![ReportKeyValue {
                    key: "ECU".to_string(),
                    value: "VCU_Gen2".to_string(),
                }],
                engineer_info: vec![ReportKeyValue {
                    key: "Tester".to_string(),
                    value: "Alice".to_string(),
                }],
                setup_info: vec![ReportKeyValue {
                    key: "Bench".to_string(),
                    value: "HIL-01".to_string(),
                }],
                external_refs: vec![ReportExternalRef {
                    title: "DOORS-PT".to_string(),
                    url: "https://example.com/doors".to_string(),
                    description: "Main Req".to_string(),
                }],
                environment_info: vec![ReportKeyValue {
                    key: "CanX".to_string(),
                    value: "0.1.0".to_string(),
                }],
            },
            last_saved_reports: Vec::new(),
        }
    }

    #[test]
    fn html_report_renders_all_sections_rich_blocks_and_sanitizes_html() {
        let tmp = std::env::temp_dir().join(format!("canx_tr_unit_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let img_file = tmp.join("sample.png");
        // Tiny valid 1x1 PNG bytes
        let png_bytes: &[u8] = &[
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48,
            0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00,
            0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49, 0x44, 0x41, 0x54, 0x78,
            0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00,
            0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
        ];
        std::fs::write(&img_file, png_bytes).unwrap();

        let snap = sample_snapshot(Some("sample.png".to_string()));
        let mut cfg = TestReportConfig::default();
        assert_eq!(cfg.theme, "industrial_classic");
        let css_file = tmp.join("custom.css");
        std::fs::write(&css_file, "/*MARKER_CSS*/ body { letter-spacing: 0.1px; }").unwrap();
        cfg.custom_css_path = Some("custom.css".to_string());

        let html = render_html_report("DemoProj", &snap, &cfg, &tmp, None, "r_assets");
        assert!(html.contains("class=\"layout theme-classic\""));
        assert!(html.contains("--canx-navy"));
        assert!(!html.contains("--canoe-"));
        assert!(html.contains("class=\"sidebar\""));
        assert!(html.contains("donut-svg"));
        assert!(html.contains("waveform-svg"));
        assert!(html.contains("data:image/png;base64,"));
        assert!(html.contains("Signal Matrix"));
        assert!(html.contains("Bench Params"));
        assert!(html.contains("Limit Checks"));
        assert!(html.contains("UDS Response"));
        assert!(html.contains("0000:  62 F1 90 41 42 43"));
        assert!(html.contains("Payload JSON"));
        assert!(html.contains("Verified against spec"));
        assert!(html.contains("Recent CAN Trace"));
        assert!(html.contains("MCU_Status"));
        assert!(html.contains("MARKER_CSS"));
        assert!(html.contains("Safe <b>Text</b>"));
        assert!(!html.contains("<script>evil()</script>"));
        assert!(!html.contains("onclick='alert(1)'"));

        // External assets mode (embed_images = false)
        cfg.embed_images = false;
        let out_html = tmp.join("ext_report.html");
        write_test_report_file("DemoProj", &tmp, &snap, &cfg, "html", &out_html).unwrap();
        let ext_body = std::fs::read_to_string(&out_html).unwrap();
        assert!(ext_body.contains("ext_report_assets/001_sample.png"));
        assert!(tmp.join("ext_report_assets/001_sample.png").exists());

        // Chinese localization + industrial_compact theme
        cfg.language = "zh".to_string();
        cfg.theme = "industrial_compact".to_string();
        let zh_html = render_html_report("DemoProj", &snap, &cfg, &tmp, None, "r_assets");
        assert!(zh_html.contains("theme-compact"));
        assert!(zh_html.contains("--canx-navy"));
        assert!(!zh_html.contains("--canoe-"));
        assert!(zh_html.contains("1. 测试概览与环境信息"));
        assert!(zh_html.contains("仅看失败"));

        // Custom HTML template injection
        let tpl = tmp.join("tpl.html");
        std::fs::write(
            &tpl,
            "<html><head><title>{{REPORT_TITLE}}</title></head><body>VERDICT={{OVERALL_VERDICT}} {{REPORT_HTML_BODY}}</body></html>",
        )
        .unwrap();
        cfg.custom_template_path = Some("tpl.html".to_string());
        let tpl_html = render_html_report("DemoProj", &snap, &cfg, &tmp, None, "r_assets");
        assert!(tpl_html.starts_with("<html><head><title>Powertrain_ECU_Tester</title></head><body>VERDICT="));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn legacy_report_theme_values_render_with_canx_css_vars() {
        let tmp = std::env::temp_dir().join(format!("canx_tr_legacy_{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&tmp).unwrap();
        let snap = sample_snapshot(None);

        let mut cfg_classic = TestReportConfig::default();
        cfg_classic.theme = "canoe_classic".to_string();
        let html_classic = render_html_report("DemoProj", &snap, &cfg_classic, &tmp, None, "r_assets");
        assert!(html_classic.contains("class=\"layout theme-classic\""));
        assert!(html_classic.contains("--canx-navy"));
        assert!(!html_classic.contains("--canoe-"));

        let mut cfg_compact = TestReportConfig::default();
        cfg_compact.theme = "canoe_compact".to_string();
        let html_compact = render_html_report("DemoProj", &snap, &cfg_compact, &tmp, None, "r_assets");
        assert!(html_compact.contains("class=\"layout theme-compact\""));
        assert!(html_compact.contains("--canx-navy"));
        assert!(!html_compact.contains("--canoe-"));

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn junit_xml_escapes_and_counts_accurately() {
        let snap = sample_snapshot(None);
        let xml = render_junit_xml_report(&snap);
        assert!(xml.contains("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("tests=\"2\" failures=\"1\""));
        assert!(xml.contains("<failure message=\"FAIL: Torque too low\">"));
        assert!(xml.contains("PT_BMS_ECUTEST_001 - SOC Check"));
        assert!(xml.contains("<system-out>"));
    }

    #[test]
    fn base64_encodes_rfc4648_vectors() {
        assert_eq!(encode_base64(b""), "");
        assert_eq!(encode_base64(b"f"), "Zg==");
        assert_eq!(encode_base64(b"fo"), "Zm8=");
        assert_eq!(encode_base64(b"foo"), "Zm9v");
        assert_eq!(encode_base64(b"foobar"), "Zm9vYmFy");
    }
}
