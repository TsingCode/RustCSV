//! 主界面：RustCSV 视觉（深/浅主题、菜单、标签页、工具栏、虚拟滚动表格、状态栏）。

use gpui::{
    actions, div, point, prelude::FluentBuilder as _, px, size, uniform_list, App,
    AppContext as _, Bounds, ClickEvent, Context, CursorStyle, Div, Entity, ExternalPaths,
    FocusHandle, Focusable, FontWeight, InteractiveElement as _, IntoElement, KeyBinding,
    KeyDownEvent, ListHorizontalSizingBehavior, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement as _, PathPromptOptions, Pixels, Render, ScrollStrategy,
    ScrollHandle, SharedString, StatefulInteractiveElement as _, Styled as _, TaskExt as _,
    UniformListScrollHandle, Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea,
    WindowOptions,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::sync::Arc;

use crate::data::{self, CsvData};
use rustcsv_core::i18n::{self, t};
use rustcsv_core::tf;
use crate::document::{self, Document, ViewOptions};
use crate::icons::{icon_colored, logo};
use crate::input::{self, TextInput, TextInputEvent};
use crate::theme::*;

// ============================================================
// Actions
// ============================================================

actions!(
    rustcsv,
    [OpenFile, Escape, SaveFile, SaveAs, ToggleEditMode, FocusSearch, Undo, Redo, Quit, ToggleLanguage]
);

const MOD: &str = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };

/// 界面字体：各平台自带的中文 UI 字体
const UI_FONT: &str = if cfg!(target_os = "macos") {
    // 系统界面字体（苹方 / San Francisco），中文由 CoreText 自动回退到苹方
    ".SystemUIFont"
} else if cfg!(target_os = "windows") {
    "Microsoft YaHei UI"
} else {
    "Noto Sans CJK SC"
};

// ============================================================
// 标签页 / 弹层状态
// ============================================================

pub struct Tab {
    pub id: u64,
    pub doc: Document,
    pub scroll: UniformListScrollHandle,
    /// 当前选中单元格（选区的活动角）：(显示行号, 列号)
    pub selected: Option<(usize, usize)>,
    /// 选区的另一角；None 表示只选中一个单元格
    pub anchor: Option<(usize, usize)>,
    pub view_gen: u64,
    pub viewport: Cell<Option<Bounds<Pixels>>>,
    pub saving: bool,
    /// 流式加载进度：(已读字节, 总字节)。None 表示加载完成。
    pub loading: Option<(u64, u64)>,
    /// 「保存并关闭」：保存成功后自动关闭此标签页
    pub close_after_save: bool,
}

impl Tab {
    fn new(id: u64, doc: Document) -> Self {
        Self {
            id,
            doc,
            scroll: UniformListScrollHandle::new(),
            selected: None,
            anchor: None,
            view_gen: 0,
            viewport: Cell::new(None),
            saving: false,
            loading: None,
            close_after_save: false,
        }
    }
}

#[derive(Clone)]
enum Popup {
    File,
    Edit,
    View,
    Help,
    Settings,
    Columns,
    /// 表头列菜单：列号
    Head(usize),
    /// 全部标签页列表
    Tabs,
    /// 单元格右键菜单
    Cell,
    /// 行号右键菜单：显示行号（显示顺序）
    Row(usize),
}

/// 拖动选择的方式
#[derive(Clone, Copy, PartialEq)]
enum DragSel {
    Cells,
}

/// 按住行号拖动排序的状态。
#[derive(Clone, Copy)]
struct RowDrag {
    tab: u64,
    /// 被拖动的显示行号
    from: usize,
    start_y: f32,
    /// 插入位置（0..=n，表示插到第 g 行之前）
    target: usize,
    /// 是否已超过阈值进入拖动
    active: bool,
    /// 当前鼠标位置（窗口坐标），用于跟随光标的提示
    cur: (f32, f32),
}

#[derive(Clone, Copy, PartialEq)]
enum CopyKind {
    Plain,
    WithHeader,
    Markdown,
}

/// 选区统计的缓存键：选区或数据变化时重新统计
#[derive(Clone, PartialEq)]
struct StatsKey {
    tab: u64,
    rows: (usize, usize),
    cols: Vec<usize>,
    revision: u64,
    view_gen: u64,
}

/// 选区矩形：(起始行, 结束行, 起始可见列位置, 结束可见列位置)，均含两端。
fn sel_rect(tab: &Tab, vis: &[usize]) -> Option<(usize, usize, usize, usize)> {
    let n = tab.doc.order.len();
    let (r, c) = tab.selected?;
    if n == 0 || vis.is_empty() {
        return None;
    }
    let pc = vis.iter().position(|x| *x == c)?;
    let (ar, apc) = match tab.anchor {
        Some((ar, ac)) => match vis.iter().position(|x| *x == ac) {
            Some(p) => (ar, p),
            None => (r, pc),
        },
        None => (r, pc),
    };
    let (r, ar) = (r.min(n - 1), ar.min(n - 1));
    Some((r.min(ar), r.max(ar), pc.min(apc), pc.max(apc)))
}

/// 一次最多复制 / 批量修改的单元格数
const COPY_MAX_CELLS: usize = 2_000_000;
const COPY_MAX_BYTES: usize = 256 << 20;
const BATCH_MAX_CELLS: usize = 200_000;
const STATS_MAX_CELLS: usize = 10_000_000;

#[derive(Clone)]
enum Dialog {
    Shortcuts,
    Info,
    About,
    Filter { col: usize, text: String },
    Sort { col: usize, desc: bool },
    /// 关闭有未保存修改的标签页前确认
    ConfirmClose { tab_id: u64 },
}

struct Editing {
    tab_id: u64,
    raw_row: usize,
    col: usize,
    input: Entity<TextInput>,
    original: String,
}

/// 预览面板里的多行编辑器（编辑模式下跟随选中单元格）。
struct PanelEdit {
    tab_id: u64,
    raw_row: usize,
    col: usize,
    input: Entity<TextInput>,
    /// 文档中的原始值（可能含 \r\n）
    original: String,
    /// 编辑器初始文本（\r\n 已归一为 \n）
    base: String,
    crlf: bool,
}

/// 面板内可编辑的单元格最大字节数，超出只读预览。
const PANEL_EDIT_MAX: usize = 256 * 1024;
/// 单行文本超过此长度时，双击 / Enter 改到预览面板编辑。
const INLINE_EDIT_MAX: usize = 120;

#[derive(Clone, Copy)]
struct SbDrag {
    horizontal: bool,
    grab: f32,
    track: f32,
    thumb: f32,
}

struct ColResize {
    col: usize,
    start_x: f32,
    start_w: f32,
}

/// 按住表头左右拖动排序的状态。
#[derive(Clone, Copy)]
struct ColDrag {
    tab: u64,
    /// 被拖动的列 id
    col: usize,
    start_x: f32,
    /// 插入位置（按可见列计，0..=可见列数，表示插到第 g 个可见列之前）
    target: usize,
    active: bool,
    cur: (f32, f32),
}

const ZOOMS: [u32; 10] = [70, 80, 90, 100, 110, 120, 130, 140, 150, 160];
const DEFAULT_ROW_H: f32 = 42.0;
const COMPACT_ROW_H: f32 = 32.0;

// ============================================================
// Root view
// ============================================================

pub struct CsvViewer {
    tabs: Vec<Tab>,
    active: u64,
    next_id: u64,
    focus: FocusHandle,
    search_input: Entity<TextInput>,
    popup: Option<Popup>,
    dialog: Option<Dialog>,
    zoom: u32,
    compact: bool,
    edit_mode: bool,
    sb_drag: Option<SbDrag>,
    col_resize: Option<ColResize>,
    editing: Option<Editing>,
    row_drag: Option<RowDrag>,
    col_drag: Option<ColDrag>,
    /// 最近一次表头拖动结束的时间：拖完松手时不再弹出列菜单
    col_drag_end: Option<std::time::Instant>,
    /// 行菜单里「插入 N 行」的数量输入
    row_count_inputs: [Entity<TextInput>; 2],
    drop_hover: bool,
    /// 弹层锚点（窗口坐标）
    popup_pos: (f32, f32),
    /// 筛选 / 排序对话框的临时输入
    modal_input: Entity<TextInput>,
    modal_col: Option<usize>,
    pending_focus: bool,
    pending_modal_focus: bool,
    detail_copied: bool,
    /// 预览面板高度（可拖拽调整）
    detail_h: f32,
    /// 预览面板拖拽：(按下时的 y, 按下时的高度)
    detail_drag: Option<(f32, f32)>,
    panel: Option<PanelEdit>,
    focus_panel: bool,
    tabs_scroll: ScrollHandle,
    drag_sel: Option<DragSel>,
    /// 状态栏短暂提示（如「已复制 3 行 × 2 列」）
    toast: Option<String>,
    toast_gen: u64,
    sel_stats: Option<(StatsKey, Option<data::Stats>)>,
    scrolled_tab: u64,
    /// 还需要请求「滚动到活动标签」的帧数（首帧时滚动容器状态尚未建立，需补一帧）
    tab_scroll_frames: u8,
    win_title: String,
}

impl CsvViewer {
    pub fn new(initial_paths: Vec<PathBuf>, open_demo: bool, cx: &mut Context<Self>) -> Self {
        let search_input = cx.new(|cx| {
            TextInput::new(t("搜索表格内容…", "Search the table…"), "", cx).with_font_size(13.0, 20.0)
        });
        let modal_input = cx.new(|cx| TextInput::new(t("包含以下内容", "Contains…"), "", cx));
        let row_count_inputs = [
            cx.new(|cx| TextInput::new("1", "1", cx).with_font_size(13.0, 18.0)),
            cx.new(|cx| TextInput::new("1", "1", cx).with_font_size(13.0, 18.0)),
        ];
        // 在数量框里按 Enter：直接插入（0 = 上方，1 = 下方）
        for (k, input) in row_count_inputs.iter().enumerate() {
            cx.subscribe(input, move |this, _input, ev: &TextInputEvent, cx| {
                if !matches!(ev, TextInputEvent::Submit) {
                    return;
                }
                let popup = this.popup.clone();
                let n = this.row_count(k, cx);
                match popup {
                    Some(Popup::Row(_)) => {
                        this.popup = None;
                        this.insert_rows_relative(k == 0, n, cx);
                    }
                    Some(Popup::Head(col)) => {
                        this.popup = None;
                        this.insert_col_relative(col, k == 0, n, cx);
                    }
                    _ => return,
                }
                this.pending_focus = true;
                cx.notify();
            })
            .detach();
        }
        cx.subscribe(&modal_input, |this, _input, ev: &TextInputEvent, cx| {
            if matches!(ev, TextInputEvent::Submit) {
                if let Some(Dialog::Filter { .. }) = this.dialog.clone() {
                    let text = this.modal_input.read(cx).text().to_string();
                    let col = this.modal_col.unwrap_or(0);
                    if let Some(tab) = this.active_tab_mut() {
                        tab.doc.filter_col = Some(col);
                        tab.doc.filter_text = text;
                    }
                    this.dialog = None;
                    this.recompute(cx);
                    this.pending_focus = true;
                    cx.notify();
                }
            }
        })
        .detach();
        cx.subscribe(&search_input, |this, _input, ev: &TextInputEvent, cx| {
            if matches!(ev, TextInputEvent::Changed) {
                let text = this.search_input.read(cx).text().to_string();
                if let Some(tab) = this.active_tab_mut() {
                    tab.doc.query = text;
                }
                this.recompute(cx);
                cx.notify();
            }
        })
        .detach();

        let mut this = Self {
            tabs: Vec::new(),
            active: 0,
            next_id: 1,
            focus: cx.focus_handle(),
            search_input,
            popup: None,
            dialog: None,
            zoom: 100,
            compact: false,
            edit_mode: true,
            sb_drag: None,
            col_resize: None,
            editing: None,
            row_drag: None,
            col_drag: None,
            col_drag_end: None,
            row_count_inputs,
            drop_hover: false,
            popup_pos: (0.0, 0.0),
            modal_input,
            modal_col: None,
            pending_focus: false,
            pending_modal_focus: false,
            detail_copied: false,
            detail_h: DETAIL_H,
            detail_drag: None,
            panel: None,
            focus_panel: false,
            tabs_scroll: ScrollHandle::new(),
            drag_sel: None,
            toast: None,
            toast_gen: 0,
            sel_stats: None,
            scrolled_tab: 0,
            tab_scroll_frames: 0,
            win_title: String::new(),
        };
        if open_demo {
            this.open_demo(cx);
        }
        for path in initial_paths {
            this.open_path(path, cx);
        }
        this
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.iter().find(|t| t.id == self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == self.active)
    }

    fn tab_mut(&mut self, id: u64) -> Option<&mut Tab> {
        self.tabs.iter_mut().find(|t| t.id == id)
    }

    fn row_h(&self) -> f32 {
        (if self.compact { COMPACT_ROW_H } else { DEFAULT_ROW_H }) * self.zoom as f32 / 100.0
    }

    fn scale(&self) -> f32 {
        self.zoom as f32 / 100.0
    }

    /// 行号列宽度：按当前行数的位数自适应（行号到 8、9 位时固定 58px 放不下会换行错位），
    /// 至少 NUM_W。随缩放一起变化。
    fn num_w(&self) -> f32 {
        let digits = self.active_tab().map(|t| t.doc.order.len()).unwrap_or(0).max(1).ilog10() as f32 + 1.0;
        let text_w = digits * 7.6 * self.scale() + 22.0;
        NUM_W.max(text_w)
    }

    fn modal_input_text(&self, cx: &App) -> String {
        self.modal_input.read(cx).text().to_string()
    }

    /// 切换界面语言：立即生效并记住选择（下次启动沿用）。
    fn toggle_language(&mut self, cx: &mut Context<Self>) {
        let en = !i18n::is_en();
        i18n::set_en(en);
        crate::settings::save_lang(en);
        self.popup = None;
        self.sync_placeholders(cx);
        if cfg!(target_os = "macos") {
            set_mac_menus(cx);
        }
        self.toast(t("已切换为中文", "Switched to English"), cx);
        cx.refresh_windows();
    }

    /// 输入框占位文字随语言更新。
    fn sync_placeholders(&mut self, cx: &mut Context<Self>) {
        let pairs = [
            (self.search_input.clone(), t("搜索表格内容…", "Search the table…")),
            (self.modal_input.clone(), t("包含以下内容", "Contains…")),
        ];
        for (input, ph) in pairs {
            input.update(cx, |i, cx| i.set_placeholder(ph, cx));
        }
        if let Some(pe) = &self.panel {
            let ph = t("（空单元格，直接输入内容）", "(Empty cell — start typing)");
            pe.input.update(cx, |i, cx| i.set_placeholder(ph, cx));
        }
    }

    fn focus_root(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    // ---- 打开 / 加载 ------------------------------------------------

    fn open_file_dialog(&mut self, cx: &mut Context<Self>) {
        let receiver = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(t("选择要打开的 CSV 文件", "Choose CSV files to open").into()),
        });
        cx.spawn(async move |this, cx| {
            let paths = match receiver.await {
                Ok(Ok(Some(paths))) => paths,
                Ok(Ok(None)) => return Ok(()),
                Ok(Err(e)) => return Err(e),
                Err(e) => return Err(anyhow::anyhow!(tf!("文件对话框失败: {e}", "File dialog failed: {e}"))),
            };
            for path in paths {
                this.update(cx, |this, cx| this.open_path(path, cx))?;
            }
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    fn open_path(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        use crate::data::LoadEvent;
        let (tx, rx) = async_channel::unbounded::<LoadEvent>();
        std::thread::Builder::new()
            .name("csv-stream".into())
            .spawn(move || data::stream_csv(path, tx))
            .ok();
        cx.spawn(async move |this, cx| {
            let mut tab_id: Option<u64> = None;
            while let Ok(ev) = rx.recv().await {
                let this = this.clone();
                let result: Result<(), anyhow::Error> = cx.update(|cx| {
                    this.update(cx, |this, cx| -> Result<(), anyhow::Error> {
                        tab_id = this.on_load_event(tab_id, ev, cx);
                        cx.notify();
                        Ok(())
                    })??;
                    Ok(())
                });
                if result.is_err() {
                    break;
                }
            }
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    /// 处理后台流式解析发来的一批数据，返回该次加载对应的标签页 id。
    fn on_load_event(&mut self, tab_id: Option<u64>, ev: crate::data::LoadEvent, cx: &mut Context<Self>) -> Option<u64> {
        use crate::data::LoadEvent;
        match ev {
            LoadEvent::Meta(data) => {
                let id = self.next_id;
                self.next_id += 1;
                let mut tab = Tab::new(id, Document::new(data));
                tab.loading = Some((0, tab.doc.data.file_len));
                self.tabs.push(tab);
                self.active = id;
                self.popup = None;
                self.editing = None;
                let input = self.search_input.clone();
                input.update(cx, |i, cx| i.set_text("", cx));
                self.pending_focus = true;
                Some(id)
            }
            LoadEvent::Rows { chunk, widths, n_cols, bytes_done } => {
                let id = match tab_id.or_else(|| self.tabs.last().map(|t| t.id)) {
                    Some(id) => id,
                    None => return tab_id,
                };
                let need_recompute;
                {
                    let tab = self.tab_mut(id)?;
                    // 只追加一块行索引（每行 4 字节），单元格仍在映射文件里
                    let data = Arc::make_mut(&mut tab.doc.data);
                    data.push_chunk(chunk, n_cols);
                    data.col_widths = widths;
                    tab.doc.rows_appended();
                    need_recompute = tab.doc.is_filtered() || tab.doc.is_sorted();
                    if let Some(l) = tab.loading.as_mut() {
                        l.0 = bytes_done.min(l.1);
                    }
                }
                if need_recompute {
                    self.recompute_tab(id, cx);
                }
                Some(id)
            }
            LoadEvent::Done { parse_ms } => {
                let id = match tab_id.or_else(|| self.tabs.last().map(|t| t.id)) {
                    Some(id) => id,
                    None => return tab_id,
                };
                let need_recompute;
                {
                    let tab = self.tab_mut(id)?;
                    tab.loading = None;
                    Arc::make_mut(&mut tab.doc.data).parse_ms = parse_ms;
                    need_recompute = tab.doc.is_filtered() || tab.doc.is_sorted();
                }
                if need_recompute {
                    self.recompute_tab(id, cx);
                }
                Some(id)
            }
            LoadEvent::Failed(msg) => {
                let id = self.next_id;
                self.next_id += 1;
                let data = Arc::new(CsvData::message(t("无法打开文件", "Cannot open file"), msg));
                self.tabs.push(Tab::new(id, Document::new(data)));
                self.active = id;
                Some(id)
            }
        }
    }

    fn add_tab(&mut self, data: Arc<CsvData>, cx: &mut Context<Self>) {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab::new(id, Document::new(data)));
        self.active = id;
        self.popup = None;
        self.editing = None;
        let input = self.search_input.clone();
        input.update(cx, |i, cx| i.set_text("", cx));
        self.pending_focus = true;
        cx.notify();
    }

    fn open_demo(&mut self, cx: &mut Context<Self>) {
        let task = cx.background_spawn(async { data::demo_data() });
        cx.spawn(async move |this, cx| {
            let data = task.await;
            this.update(cx, |this, cx| this.add_tab(data, cx))?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    /// 点击标签页 ✕：有未保存修改时先弹确认框。
    fn request_close_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        // 先把该标签页上正在进行的格内编辑 / 面板编辑落到文档里，再判断是否有改动
        if self.editing.as_ref().map(|e| e.tab_id) == Some(id) {
            self.commit_edit(window, cx);
        }
        if self.panel.as_ref().map(|pe| pe.tab_id) == Some(id) {
            self.commit_panel(cx);
        }
        let dirty = self.tabs.iter().find(|t| t.id == id).map(|t| t.doc.is_dirty()).unwrap_or(false);
        if dirty {
            self.popup = None;
            self.dialog = Some(Dialog::ConfirmClose { tab_id: id });
            cx.notify();
        } else {
            self.close_tab(id, cx);
        }
    }

    fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.panel.as_ref().map(|pe| pe.tab_id) == Some(id) {
            self.panel = None;
        }
        if matches!(self.dialog, Some(Dialog::ConfirmClose { tab_id }) if tab_id == id) {
            self.dialog = None;
        }
        let Some(pos) = self.tabs.iter().position(|t| t.id == id) else {
            return;
        };
        self.tabs.remove(pos);
        if self.active == id {
            self.active = self
                .tabs
                .get(pos.min(self.tabs.len().saturating_sub(1)))
                .map(|t| t.id)
                .unwrap_or(0);
            let q = self.active_tab().map(|t| t.doc.query.clone()).unwrap_or_default();
            let input = self.search_input.clone();
            input.update(cx, |i, cx| i.set_text(&q, cx));
        }
        self.editing = None;
        self.popup = None;
        cx.notify();
    }

    // ---- 视图重算（搜索 / 筛选 / 排序）------------------------------

    fn recompute(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab().map(|t| t.id) {
            self.recompute_tab(id, cx);
        }
    }

    fn recompute_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(tab_id) else {
            return;
        };
        tab.view_gen += 1;
        let gen = tab.view_gen;
        let data = tab.doc.data.clone();
        let ViewOptions { query, filter_col, filter_text, sort_col, sort_desc } = tab.doc.options();
        // 大文件：防抖 150ms，连续输入时只对最后一次输入整表扫描
        let debounce = data.file_len > (64 << 20);
        cx.spawn(async move |this, cx| {
            if debounce {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                let current = this.update(cx, |this, _| this.tab_mut(tab_id).map(|t| t.view_gen) == Some(gen))?;
                if !current {
                    return Ok(());
                }
            }
            let order = cx
                .background_spawn(async move {
                    data::compute_view(&data, &query, filter_col, &filter_text, sort_col, sort_desc)
                })
                .await;
            this.update(cx, |this, cx| {
                let Some(tab) = this.tab_mut(tab_id) else {
                    return;
                };
                if tab.view_gen != gen {
                    return;
                }
                tab.doc.apply_view(order);
                let n = tab.doc.order.len();
                if let Some((r, c)) = tab.selected {
                    if n == 0 {
                        tab.selected = None;
                    } else if r >= n {
                        tab.selected = Some((n - 1, c));
                    }
                }
                cx.notify();
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    // ---- 编辑 / 撤销重做 / 保存 --------------------------------------

    fn begin_edit(&mut self, raw_row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let original = tab.doc.raw_cell(raw_row, col);
        let tab_id = tab.id;
        // 多行 / 长文本：改到预览面板里编辑
        if self.edit_mode
            && original.len() <= PANEL_EDIT_MAX
            && (data::is_multiline(&original) || original.len() > INLINE_EDIT_MAX)
        {
            self.focus_panel = true;
            cx.notify();
            return;
        }
        self.commit_panel(cx);
        let size = 14.0 * self.scale();
        let init = original.clone();
        let input = cx.new(|cx| TextInput::new("", &init, cx).with_font_size(size, size + 6.0));
        let handle = input.read(cx).focus_handle.clone();
        cx.subscribe_in(&input, window, |this, _input, ev: &TextInputEvent, window, cx| match ev {
            TextInputEvent::Submit => this.commit_edit(window, cx),
            TextInputEvent::Cancel => {
                this.editing = None;
                this.focus_root(window, cx);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        self.editing = Some(Editing { tab_id, raw_row, col, input, original });
        window.defer(cx, move |window, cx| {
            window.focus(&handle, cx);
        });
        cx.notify();
    }

    fn commit_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = self.editing.take() else {
            return;
        };
        let new_text = editing.input.read(cx).text().to_string();
        if new_text != editing.original {
            if let Some(tab) = self.tab_mut(editing.tab_id) {
                if tab.doc.set_cell(editing.raw_row, editing.col, new_text) {
                    tab.doc.save_ms = None;
                }
            }
        }
        self.focus_root(window, cx);
        cx.notify();
    }

    fn undo(&mut self, cx: &mut Context<Self>) {
        if self.panel_dirty(cx) {
            self.revert_panel(cx);
            return;
        }
        let changed = self.active_tab_mut().map(|tab| {
            if tab.doc.undo() {
                tab.doc.save_ms = None;
                true
            } else {
                false
            }
        });
        if changed == Some(true) {
            self.recompute(cx);
            cx.notify();
        }
    }

    fn redo(&mut self, cx: &mut Context<Self>) {
        let changed = self.active_tab_mut().map(|tab| {
            if tab.doc.redo() {
                tab.doc.save_ms = None;
                true
            } else {
                false
            }
        });
        if changed == Some(true) {
            self.recompute(cx);
            cx.notify();
        }
    }

    fn save_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.commit_edit(window, cx);
        }
        self.commit_panel(cx);
        if let Some(id) = self.active_tab().map(|t| t.id) {
            self.save_tab(id, cx);
        }
    }

    /// 另存为：弹出系统保存对话框，写成一个新文件，原文件保持不动；保存后当前标签页切到新文件。
    fn save_as_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.commit_edit(window, cx);
        }
        self.commit_panel(cx);
        let Some(tab) = self.active_tab() else {
            return;
        };
        if tab.saving || tab.loading.is_some() {
            return;
        }
        let tab_id = tab.id;
        let name = tab.doc.data.name.clone();
        let (dir, suggested) = match tab.doc.data.path.as_ref().and_then(|p| p.parent()) {
            Some(dir) if !dir.as_os_str().is_empty() => {
                let stem = PathBuf::from(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled".into());
                (dir.to_path_buf(), tf!("{stem} - 副本.csv", "{stem} - copy.csv"))
            }
            _ => {
                let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                (dir, "untitled.csv".to_string())
            }
        };
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(p))) => p,
                Ok(Ok(None)) => return Ok(()),
                Ok(Err(e)) => {
                    this.update(cx, |this, cx| this.toast(tf!("保存对话框失败：{e:#}", "Save dialog failed: {e:#}"), cx))?;
                    return Ok(());
                }
                Err(e) => {
                    this.update(cx, |this, cx| this.toast(tf!("保存对话框失败：{e}", "Save dialog failed: {e}"), cx))?;
                    return Ok(());
                }
            };
            this.update(cx, |this, cx| {
                this.save_tab_to(tab_id, Some(path), cx);
                cx.notify();
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    fn save_tab(&mut self, tab_id: u64, cx: &mut Context<Self>) {
        self.save_tab_to(tab_id, None, cx);
    }

    /// 保存标签页：target 为 None 时覆盖原文件，Some(path) 时另存到该路径。
    fn save_tab_to(&mut self, tab_id: u64, target: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_mut(tab_id) else {
            return;
        };
        if tab.saving || tab.loading.is_some() {
            tab.close_after_save = false;
            return;
        }
        if target.is_none() && tab.doc.data.path.is_none() {
            tab.close_after_save = false;
            return;
        }
        tab.saving = true;
        let data = tab.doc.data.clone();
        let cursor_at_save = tab.doc.cursor;
        cx.notify();
        let is_save_as = target.is_some();
        let task = cx.background_spawn(async move {
            let t0 = std::time::Instant::now();
            let res = match &target {
                Some(p) => data::save_csv_as(&data, p),
                None => data::save_csv(&data),
            };
            match res {
                Ok(saved) => Ok((saved, data.edits.clone(), t0.elapsed().as_millis())),
                Err(e) => Err(format!("{e:#}")),
            }
        });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                let mut close = false;
                let mut saved_name: Option<String> = None;
                let mut reset_view = false;
                if let Some(tab) = this.tab_mut(tab_id) {
                    tab.saving = false;
                    match result {
                        Ok((saved, snapshot, ms)) => {
                            let structural = saved.structural;
                            let path = saved.path.clone();
                            // 切换到新文件的映射；保存过程中新做的修改继续保留
                            tab.doc.apply_saved(saved, &snapshot, cursor_at_save);
                            tab.doc.save_ms = Some(ms);
                            if is_save_as {
                                // 另存为：标签页跟随新文件
                                let d = Arc::make_mut(&mut tab.doc.data);
                                d.path = Some(path.clone());
                                d.name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                                saved_name = Some(d.name.clone());
                            }
                            if structural {
                                // 结构已写入文件：选择 / 搜索框跟随重置后的视图
                                tab.selected = None;
                                tab.anchor = None;
                                reset_view = true;
                            }
                            close = tab.close_after_save;
                        }
                        // 保存失败：不关闭，错误显示在状态栏
                        Err(e) => tab.doc.save_err = Some(e),
                    }
                    tab.close_after_save = false;
                }
                if reset_view {
                    this.editing = None;
                    this.panel = None;
                    this.drag_sel = None;
                    this.row_drag = None;
                    let input = this.search_input.clone();
                    input.update(cx, |i, cx| i.set_text("", cx));
                }
                if let Some(name) = saved_name {
                    this.toast(tf!("已另存为 {name}", "Saved as {name}"), cx);
                }
                if close {
                    this.close_tab(tab_id, cx);
                }
                cx.notify();
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    /// 导出筛选结果：把当前视图里可见的行（按当前顺序）和可见的列写成一个新的 CSV 文件。
    fn export_filtered(&mut self, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.editing = None;
        }
        self.commit_panel(cx);
        let Some(tab) = self.active_tab() else {
            return;
        };
        let tab_id = tab.id;
        let name = tab.doc.data.name.clone();
        let (dir, suggested) = match tab.doc.data.path.as_ref().and_then(|p| p.parent()) {
            Some(dir) if !dir.as_os_str().is_empty() => {
                let stem = PathBuf::from(&name).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "untitled".into());
                (dir.to_path_buf(), tf!("{stem} - 筛选结果.csv", "{stem} - filtered.csv"))
            }
            _ => {
                let dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
                (dir, t("筛选结果.csv", "filtered.csv").to_string())
            }
        };
        let receiver = cx.prompt_for_new_path(&dir, Some(&suggested));
        cx.spawn(async move |this, cx| {
            let path = match receiver.await {
                Ok(Ok(Some(p))) => p,
                Ok(Ok(None)) => return Ok(()),
                Ok(Err(e)) => {
                    this.update(cx, |this, cx| this.toast(tf!("保存对话框失败：{e:#}", "Save dialog failed: {e:#}"), cx))?;
                    return Ok(());
                }
                Err(e) => {
                    this.update(cx, |this, cx| this.toast(tf!("保存对话框失败：{e}", "Save dialog failed: {e}"), cx))?;
                    return Ok(());
                }
            };
            // 取点击时刻的视图快照：可见行（行 id）与可见列（列 id）
            let snap = this.update(cx, |this, _| {
                let tab = this.tabs.iter().find(|t| t.id == tab_id)?;
                let cols = tab.doc.visible_cols();
                let n = tab.doc.order.len();
                let mut rows = Vec::with_capacity(n);
                for i in 0..n {
                    if let Some(li) = tab.doc.order.get(i) {
                        if let Some(id) = tab.doc.row_id(li) {
                            rows.push(id);
                        }
                    }
                }
                Some((tab.doc.data.clone(), cols, rows))
            })?;
            let Some((data, cols, rows)) = snap else {
                return Ok(());
            };
            let n_rows = rows.len();
            let cols: Vec<u32> = cols.iter().map(|c| *c as u32).collect();
            let task = cx.background_spawn(async move { data::export_csv(&data, &path, &rows, &cols) });
            let res = task.await;
            this.update(cx, |this, cx| match res {
                Ok(bytes) => this.toast(
                    tf!("已导出 {} 行 · {:.1} MB", "Exported {} rows · {:.1} MB", fmt_num(n_rows), bytes as f64 / 1048576.0),
                    cx,
                ),
                Err(e) => this.toast(tf!("导出失败：{e:#}", "Export failed: {e:#}"), cx),
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    // ---- 滚动条 ------------------------------------------------------

    fn scroll_metrics(&self) -> (f32, f32, f32, f32, f32, f32) {
        let Some(tab) = self.active_tab() else {
            return (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        };
        let Some(b) = tab.viewport.get() else {
            return (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
        };
        let vw = b.size.width.as_f32();
        let vh = b.size.height.as_f32();
        let content_h = tab.doc.order.len() as f32 * self.row_h();
        let content_w: f32 = tab
            .doc
            .visible_cols()
            .iter()
            .map(|c| tab.doc.base_width(*c) * self.scale())
            .sum();
        let max_x = (content_w + self.num_w() - vw).max(0.0);
        let max_y = (content_h - vh).max(0.0);
        (b.origin.x.as_f32(), b.origin.y.as_f32(), vw, vh, max_x, max_y)
    }

    fn on_sb_drag(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.sb_drag else {
            return;
        };
        let (ox, oy, _vw, _vh, max_x, max_y) = self.scroll_metrics();
        let Some(tab) = self.active_tab() else {
            return;
        };
        let base = tab.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        let travel = (drag.track - drag.thumb).max(1.0);
        let new_offset = if drag.horizontal {
            let rel = ev.position.x.as_f32() - ox - drag.grab;
            let ratio = (rel / travel).clamp(0.0, 1.0);
            point(-px(ratio * max_x), offset.y)
        } else {
            let rel = ev.position.y.as_f32() - oy - drag.grab;
            let ratio = (rel / travel).clamp(0.0, 1.0);
            point(offset.x, -px(ratio * max_y))
        };
        base.set_offset(new_offset);
        cx.notify();
    }

    fn start_sb_drag(&mut self, horizontal: bool, ev: &MouseDownEvent, track: f32, thumb: f32, cx: &mut Context<Self>) {
        let (ox, oy, _vw, _vh, max_x, max_y) = self.scroll_metrics();
        let Some(tab) = self.active_tab() else {
            return;
        };
        let base = tab.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        let grab = if horizontal {
            let ratio = if max_x > 0.0 { (-offset.x.as_f32()) / max_x } else { 0.0 };
            ev.position.x.as_f32() - (ox + ratio * (track - thumb))
        } else {
            let ratio = if max_y > 0.0 { (-offset.y.as_f32()) / max_y } else { 0.0 };
            ev.position.y.as_f32() - (oy + ratio * (track - thumb))
        };
        self.sb_drag = Some(SbDrag { horizontal, grab, track, thumb });
        cx.notify();
    }

    // ---- 单元格选择 / 键盘导航 ---------------------------------------

    fn select_cell(&mut self, display_row: usize, col: usize, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.commit_edit(window, cx);
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.selected = Some((display_row, col));
            tab.anchor = None;
        }
        self.focus_root(window, cx);
        cx.notify();
    }

    // ---- 多选：区域 / 整行 / 整列 / 全选 ------------------------------

    /// Shift+点击、拖动：保持另一角不动，把活动角移到 (row, col)。
    fn extend_to(&mut self, row: usize, col: usize, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            match tab.selected {
                None => tab.selected = Some((row, col)),
                Some(cur) => {
                    if cur != (row, col) {
                        tab.anchor = tab.anchor.or(Some(cur));
                        tab.selected = Some((row, col));
                    }
                }
            }
            cx.notify();
        }
    }

    fn set_range(&mut self, anchor: (usize, usize), cursor: (usize, usize), cx: &mut Context<Self>) {
        if self.editing.is_some() {
            self.editing = None;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.anchor = (anchor != cursor).then_some(anchor);
            tab.selected = Some(cursor);
        }
        cx.notify();
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let n = tab.doc.order.len();
        if n == 0 || vis.is_empty() {
            return;
        }
        self.set_range((n - 1, *vis.last().unwrap()), (0, vis[0]), cx);
    }

    /// 选中整行；extend 时从已有选区的起始行延伸到 row。
    fn select_rows(&mut self, row: usize, extend: bool, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        if vis.is_empty() {
            return;
        }
        let from = if extend { tab.anchor.or(tab.selected).map(|(r, _)| r).unwrap_or(row) } else { row };
        self.set_range((from, *vis.last().unwrap()), (row, vis[0]), cx);
    }

    fn select_column(&mut self, col: usize, cx: &mut Context<Self>) {
        let n = self.active_tab().map(|t| t.doc.order.len()).unwrap_or(0);
        if n > 0 {
            self.set_range((n - 1, col), (0, col), cx);
        }
    }

    /// 窗口坐标 → (显示行, 可见列位置)，越界时夹到边上。用于拖动选择。
    fn cell_at(&self, x: f32, y: f32) -> Option<(usize, usize)> {
        let tab = self.active_tab()?;
        let vp = tab.viewport.get()?;
        let n = tab.doc.order.len();
        let vis = tab.doc.visible_cols();
        if n == 0 || vis.is_empty() {
            return None;
        }
        let off = tab.scroll.0.borrow().base_handle.offset();
        let top = vp.origin.y.as_f32();
        let yy = (y.clamp(top, top + vp.size.height.as_f32() - 1.0) - top) as f64 - off.y.as_f32() as f64;
        let row = ((yy / self.row_h() as f64).floor().max(0.0) as usize).min(n - 1);
        let xx = x - self.num_w() - off.x.as_f32();
        let scale = self.scale();
        let mut acc = 0.0;
        let mut pos = vis.len() - 1;
        for (i, c) in vis.iter().enumerate() {
            acc += tab.doc.base_width(*c) * scale;
            if xx < acc {
                pos = i;
                break;
            }
        }
        Some((row, pos))
    }

    /// 拖动选择中：鼠标移出表格上下边缘时自动滚动，并把选区延伸到鼠标所在单元格。
    fn on_drag_select(&mut self, mode: DragSel, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let (x, y) = (ev.position.x.as_f32(), ev.position.y.as_f32());
        let (_, _, _, _, _, max_y) = self.scroll_metrics();
        let row_h = self.row_h();
        if let Some(tab) = self.active_tab() {
            if let Some(vp) = tab.viewport.get() {
                let top = vp.origin.y.as_f32();
                let bottom = top + vp.size.height.as_f32();
                let step = if y > bottom { -row_h } else if y < top { row_h } else { 0.0 };
                if step != 0.0 {
                    let base = tab.scroll.0.borrow().base_handle.clone();
                    let off = base.offset();
                    let ny = (off.y.as_f32() + step).clamp(-max_y, 0.0);
                    base.set_offset(point(off.x, px(ny)));
                }
            }
        }
        let Some((row, pos)) = self.cell_at(x, y) else {
            return;
        };
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let _ = mode;
        self.extend_to(row, vis[pos], cx);
    }

    // ---- 行号右键菜单 / 拖动排序 --------------------------------------

    /// 右键行号：点在选区外则先选中该行，再弹出菜单。
    fn open_row_menu(&mut self, row: usize, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.active_tab().and_then(|t| {
            let vis = t.doc.visible_cols();
            sel_rect(t, &vis).map(|(r0, r1, _, _)| row >= r0 && row <= r1)
        });
        if inside != Some(true) {
            self.select_rows(row, false, cx);
        }
        let vw = window.viewport_size().width.as_f32();
        let vh = window.viewport_size().height.as_f32();
        const W: f32 = 280.0;
        const H: f32 = 360.0;
        let px_x = if x + W + 8.0 > vw { x - W } else { x }.clamp(8.0, (vw - W - 8.0).max(8.0));
        let px_y = if y + H + 8.0 > vh { (vh - H - 8.0).max(8.0) } else { y };
        self.popup_pos = (px_x, px_y);
        self.reset_count_inputs(cx);
        self.popup = Some(Popup::Row(row));
        cx.notify();
    }

    /// 行菜单里的插入数量（1..=1000，非法输入按 1）。
    fn row_count(&self, k: usize, cx: &App) -> usize {
        self.row_count_inputs[k]
            .read(cx)
            .text()
            .trim()
            .parse::<usize>()
            .unwrap_or(1)
            .clamp(1, 1000)
    }

    /// 在当前选中行区域的上方 / 下方插入 n 个空行（结构修改，可撤销）。
    fn insert_rows_relative(&mut self, above: bool, n: usize, cx: &mut Context<Self>) {
        self.commit_panel(cx);
        self.editing = None;
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, _, _)) = sel_rect(tab, &vis) else {
            return;
        };
        let at_display = if above { r0 } else { r1 + 1 };
        let n_rows = tab.doc.order.len();
        // 显示位置 → 逻辑插入点
        let at_logical = if at_display >= n_rows {
            // 插到最后一行之后：取最后一个显示行的逻辑位置 + 1
            tab.doc.order.get(n_rows.saturating_sub(1)).map(|l| l + 1).unwrap_or(0)
        } else {
            tab.doc.order.get(at_display).unwrap_or(0)
        };
        let first = {
            let tab = self.active_tab_mut().unwrap();
            let at = tab.doc.insert_rows(at_logical, n);
            tab.doc.save_ms = None;
            at
        };
        // 新行在选择上：选中第一行新行的第一列并滚动到可见
        if !self.active_tab().map(|t| t.doc.is_view_modified()).unwrap_or(true) {
            let vis = self.active_tab().map(|t| t.doc.visible_cols()).unwrap_or_default();
            if let Some(&c0) = vis.first() {
                if let Some(tab) = self.active_tab_mut() {
                    tab.selected = Some((first, c0));
                    tab.anchor = None;
                    tab.scroll.scroll_to_item(first, ScrollStrategy::Nearest);
                }
            }
        }
        self.recompute(cx);
        self.toast(tf!("已插入 {} 行", "Inserted {} row(s)", n), cx);
    }

    /// 删除选中行区域内的行。
    fn delete_selected_rows(&mut self, cx: &mut Context<Self>) {
        self.commit_panel(cx);
        self.editing = None;
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, _, _)) = sel_rect(tab, &vis) else {
            return;
        };
        let logical: Vec<usize> = (r0..=r1).filter_map(|d| tab.doc.order.get(d)).collect();
        let n = logical.len();
        if n == 0 {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.doc.delete_rows(&logical);
            tab.doc.save_ms = None;
            tab.selected = None;
            tab.anchor = None;
        }
        self.panel = None;
        self.recompute(cx);
        self.toast(tf!("已删除 {} 行", "Deleted {} row(s)", n), cx);
    }

    /// 隐藏选中行（只影响显示，不写入文件）。
    fn hide_selected_rows(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, _, _)) = sel_rect(tab, &vis) else {
            return;
        };
        let ids: Vec<u32> = (r0..=r1).filter_map(|d| tab.doc.order.get(d).and_then(|li| tab.doc.row_id(li))).collect();
        let n = ids.len();
        if n == 0 {
            return;
        }
        if let Some(tab) = self.active_tab_mut() {
            tab.doc.hide_rows(&ids);
            tab.selected = None;
            tab.anchor = None;
        }
        self.panel = None;
        self.toast(tf!("已隐藏 {} 行（可在行菜单中恢复）", "Hid {} row(s) — restore from the row menu", n), cx);
        cx.notify();
    }

    /// 恢复全部隐藏行。
    fn unhide_all_rows(&mut self, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        if !tab.doc.unhide_rows() {
            return;
        }
        if !tab.doc.is_view_modified() {
            tab.doc.order = tab.doc.plain_order();
        }
        self.recompute(cx);
        cx.notify();
    }

    /// 行 / 列拖动期间的鼠标移动（由窗口级捕获监听调用，不依赖鼠标落在哪个元素上）。
    /// 返回是否已进入拖动（进入后吞掉事件，避免底下的单元格响应悬停 / 选择）。
    fn on_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        if ev.pressed_button != Some(MouseButton::Left) {
            // 按键已在窗口外松开，没收到抬起事件
            let had = self.row_drag.is_some() || self.col_drag.is_some();
            self.row_drag = None;
            self.col_drag = None;
            if had {
                cx.notify();
            }
            return false;
        }
        if self.row_drag.is_some() {
            self.on_row_drag_move(ev, cx);
            return self.row_drag.is_some_and(|d| d.active);
        }
        if self.col_drag.is_some() {
            self.on_col_drag_move(ev, cx);
            return self.col_drag.is_some_and(|d| d.active);
        }
        false
    }

    /// 拖动中跟随光标显示的文字。
    fn drag_label(&self) -> Option<String> {
        if let Some(rd) = self.row_drag.filter(|d| d.active) {
            let to = if rd.target > rd.from { rd.target - 1 } else { rd.target };
            return Some(if to == rd.from {
                tf!("第 {} 行", "Row {}", rd.from + 1)
            } else {
                tf!("第 {} 行 → 第 {} 行", "Row {} → {}", rd.from + 1, to + 1)
            });
        }
        let cd = self.col_drag.filter(|d| d.active)?;
        let tab = self.tabs.iter().find(|t| t.id == cd.tab)?;
        let vis = tab.doc.visible_cols();
        let from = vis.iter().position(|c| *c == cd.col)?;
        let to = if cd.target > from { cd.target - 1 } else { cd.target };
        let label = tab.doc.label(cd.col);
        Some(if to == from { tf!("列「{label}」", "Column \"{label}\"") } else { tf!("列「{label}」→ 第 {} 列", "Column \"{label}\" → {}", to + 1) })
    }

    /// 拖动期间松开左键。返回是否真的拖动过（是则吞掉事件，表头不再弹出菜单）。
    fn on_drag_up(&mut self, cx: &mut Context<Self>) -> bool {
        let active = self.row_drag.is_some_and(|d| d.active) || self.col_drag.is_some_and(|d| d.active);
        if self.row_drag.is_some() {
            self.finish_row_drag(cx);
        }
        if self.col_drag.is_some() {
            self.finish_col_drag(cx);
        }
        cx.notify();
        active
    }

    /// 开始按住行号拖动：鼠标移动超过阈值后才进入拖动状态。
    fn on_row_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut rd) = self.row_drag else {
            return;
        };
        let (x, y) = (ev.position.x.as_f32(), ev.position.y.as_f32());
        rd.cur = (x, y);
        if !rd.active {
            if (y - rd.start_y).abs() < 4.0 {
                self.row_drag = Some(rd);
                return;
            }
            // 排序状态下行顺序由排序决定，拖动没有意义；加载中行索引还在变化
            let (sorted, loading) = self
                .tabs
                .iter()
                .find(|t| t.id == rd.tab)
                .map(|t| (t.doc.is_sorted(), t.loading.is_some()))
                .unwrap_or((true, false));
            if sorted || loading {
                self.row_drag = None;
                self.toast(
                    if sorted {
                        t("当前按列排序中，无法拖动调整行顺序，请先「取消排序」", "Rows are sorted by a column; clear the sort to reorder rows by dragging")
                    } else {
                        t("文件还在加载，加载完成后再拖动", "The file is still loading; try again when it's done")
                    },
                    cx,
                );
                return;
            }
            rd.active = true;
        }
        let Some(tab) = self.tabs.iter().find(|t| t.id == rd.tab) else {
            return;
        };
        let n = tab.doc.order.len();
        let row_h = self.row_h();
        let Some(vp) = tab.viewport.get() else {
            return;
        };
        let top = vp.origin.y.as_f32();
        let bottom = top + vp.size.height.as_f32();
        // 靠近上下边缘时自动滚动
        let step = if y > bottom - row_h * 0.5 {
            row_h
        } else if y < top + row_h * 0.5 {
            -row_h
        } else {
            0.0
        };
        let oy = if step != 0.0 {
            let (_, _, _, _, _, max_y) = self.scroll_metrics();
            let base = tab.scroll.0.borrow().base_handle.clone();
            let off = base.offset();
            let ny = (off.y.as_f32() + step).clamp(-max_y, 0.0);
            base.set_offset(point(off.x, px(ny)));
            ny
        } else {
            tab.scroll.0.borrow().base_handle.offset().y.as_f32()
        };
        let _ = x;
        let g = ((((y - top) as f64 - oy as f64) / row_h as f64).round() as i64).clamp(0, n as i64) as usize;
        rd.target = g;
        self.row_drag = Some(rd);
        cx.notify();
    }

    /// 松开鼠标：把行移动到目标位置（一步撤销）。
    fn finish_row_drag(&mut self, cx: &mut Context<Self>) {
        let Some(rd) = self.row_drag.take() else {
            return;
        };
        if !rd.active {
            return;
        }
        self.commit_panel(cx);
        self.panel = None;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == rd.tab) else {
            return;
        };
        if let Some(to) = tab.doc.move_row_display(rd.from, rd.target) {
            tab.doc.save_ms = None;
            // 移动后整行选中新位置
            let vis = tab.doc.visible_cols();
            if let (Some(&c0), Some(&c1)) = (vis.first(), vis.last()) {
                tab.selected = Some((to, c0));
                tab.anchor = (c1 != c0).then_some((to, c1));
            }
            tab.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            self.toast(tf!("已将第 {} 行移到第 {} 行", "Moved row {} to {}", rd.from + 1, to + 1), cx);
        }
        cx.notify();
    }

    // ---- 表头拖动排序 ------------------------------------------------

    /// 拖动表头：超过阈值后进入拖动，按鼠标位置算插入点；靠近左右边缘时自动横向滚动。
    fn on_col_drag_move(&mut self, ev: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(mut cd) = self.col_drag else {
            return;
        };
        let x = ev.position.x.as_f32();
        cd.cur = (x, ev.position.y.as_f32());
        if !cd.active {
            if (x - cd.start_x).abs() < 5.0 {
                self.col_drag = Some(cd);
                return;
            }
            cd.active = true;
        }
        let (_, _, _, _, max_x, _) = self.scroll_metrics();
        let num_w = self.num_w();
        let scale = self.scale();
        let Some(tab) = self.tabs.iter().find(|t| t.id == cd.tab) else {
            return;
        };
        let Some(vp) = tab.viewport.get() else {
            return;
        };
        let left = vp.origin.x.as_f32() + num_w;
        let right = vp.origin.x.as_f32() + vp.size.width.as_f32() - SB_W;
        let base = tab.scroll.0.borrow().base_handle.clone();
        let mut off = base.offset();
        let step = if x > right - 40.0 { -24.0 } else if x < left + 40.0 { 24.0 } else { 0.0 };
        if step != 0.0 {
            let nx = (off.x.as_f32() + step).clamp(-max_x, 0.0);
            off = point(px(nx), off.y);
            base.set_offset(off);
        }
        let vis = tab.doc.visible_cols();
        let cx_content = x - left - off.x.as_f32();
        let mut acc = 0.0;
        let mut g = vis.len();
        for (i, c) in vis.iter().enumerate() {
            let w = tab.doc.base_width(*c) * scale;
            if cx_content < acc + w / 2.0 {
                g = i;
                break;
            }
            acc += w;
        }
        cd.target = g;
        self.col_drag = Some(cd);
        cx.notify();
    }

    /// 松开鼠标：把列移到插入点（一步撤销）。
    fn finish_col_drag(&mut self, cx: &mut Context<Self>) {
        let Some(cd) = self.col_drag.take() else {
            return;
        };
        if !cd.active {
            return;
        }
        self.col_drag_end = Some(std::time::Instant::now());
        self.commit_panel(cx);
        self.editing = None;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == cd.tab) else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let g = cd.target.min(vis.len());
        // 插回原位：不移动
        if vis.get(g) == Some(&cd.col) || (g > 0 && vis[g - 1] == cd.col) {
            cx.notify();
            return;
        }
        let all = tab.doc.all_cols();
        let Some(from) = all.iter().position(|c| *c == cd.col) else {
            return;
        };
        let rest: Vec<usize> = all.iter().copied().filter(|c| *c != cd.col).collect();
        let to = if g < vis.len() {
            rest.iter().position(|c| *c == vis[g]).unwrap_or(rest.len())
        } else {
            rest.iter().position(|c| Some(c) == vis.last()).map(|i| i + 1).unwrap_or(rest.len())
        };
        let label = tab.doc.label(cd.col);
        if tab.doc.move_col(from, to) {
            tab.doc.save_ms = None;
            let new_pos = tab.doc.visible_cols().iter().position(|c| *c == cd.col).unwrap_or(0);
            self.toast(tf!("已将列「{label}」移到第 {} 列", "Moved column \"{label}\" to position {}", new_pos + 1), cx);
        }
        cx.notify();
    }

    // ---- 复制 / 粘贴 / 清空 -----------------------------------------

    fn toast(&mut self, msg: impl Into<String>, cx: &mut Context<Self>) {
        self.toast_gen += 1;
        let g = self.toast_gen;
        self.toast = Some(msg.into());
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(2600)).await;
            this.update(cx, |this, cx| {
                if this.toast_gen == g {
                    this.toast = None;
                    cx.notify();
                }
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    fn copy_selection(&mut self, kind: CopyKind, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, p0, p1)) = sel_rect(tab, &vis) else {
            return;
        };
        let cols: Vec<usize> = vis[p0..=p1].to_vec();
        let (nr, nc) = (r1 - r0 + 1, cols.len());
        if nr * nc == 1 && kind == CopyKind::Plain {
            // 单个单元格：复制原文，不加引号
            let text = tab.doc.cell(r0, cols[0]);
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
            self.toast(t("已复制 1 个单元格", "Copied 1 cell"), cx);
            return;
        }
        if nr * nc > COPY_MAX_CELLS {
            self.toast(tf!("选区有 {} 个单元格，一次最多复制 {} 个", "The selection has {} cells; at most {} can be copied at once", fmt_num(nr * nc), fmt_num(COPY_MAX_CELLS)), cx);
            return;
        }
        let headers: Option<Vec<String>> =
            (kind != CopyKind::Plain).then(|| cols.iter().map(|c| tab.doc.label(*c)).collect());
        let data = tab.doc.data.clone();
        let order = tab.doc.order.clone();
        if nr > 20_000 {
            self.toast(t("正在复制…", "Copying…"), cx);
        }
        let task = cx.background_spawn(async move {
            let raws = (r0..=r1).filter_map(|i| order.get(i)).filter_map(|li| data.row_id(li)).map(|id| id as usize);
            let res = data::copy_text(&data, raws, &cols, headers.as_deref(), kind == CopyKind::Markdown, COPY_MAX_BYTES);
            if nr > 20_000 {
                data.release_all();
            }
            res
        });
        cx.spawn(async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| match res {
                Ok(text) => {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    let what = match kind {
                        CopyKind::Plain => "",
                        CopyKind::WithHeader => t("（含表头）", " (with headers)"),
                        CopyKind::Markdown => t("为 Markdown 表格", " as a Markdown table"),
                    };
                    this.toast(tf!("已复制{what} {} 行 × {} 列", "Copied {} rows × {} columns{what}", fmt_num(nr), nc), cx);
                }
                Err(e) => this.toast(tf!("复制失败：{e}", "Copy failed: {e}"), cx),
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    /// 批量写入（一步撤销）并把选区设为写入的区域。
    fn apply_batch(&mut self, cells: Vec<(usize, usize, String)>, area: ((usize, usize), (usize, usize)), label: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let total = cells.len();
        let changed = tab.doc.set_cells(cells);
        if changed > 0 {
            tab.doc.save_ms = None;
        }
        self.set_range(area.0, area.1, cx);
        self.toast(tf!("{label} {} 个单元格（{} 个有变化）", "{label}: {} cells, {} changed", fmt_num(total), fmt_num(changed)), cx);
    }

    fn paste(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.edit_mode {
            self.toast(t("开启「编辑模式」后才能粘贴", "Turn on Edit mode to paste"), cx);
            return;
        }
        let Some(text) = cx.read_from_clipboard().and_then(|i| i.text()) else {
            return;
        };
        if self.editing.is_some() {
            self.commit_edit(window, cx);
        }
        self.commit_panel(cx);
        let grid = data::parse_tsv(&text);
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, p0, p1)) = sel_rect(tab, &vis) else {
            self.toast(t("请先选中要粘贴到的单元格", "Select the target cell first"), cx);
            return;
        };
        let n = tab.doc.order.len();
        let mut cells = Vec::new();
        let (mut r_end, mut p_end, mut clipped) = (r0, p0, false);
        let single = grid.len() == 1 && grid[0].len() == 1;
        if single && (r1 > r0 || p1 > p0) {
            // 一个值粘贴到多格选区：整片填充
            if (r1 - r0 + 1) * (p1 - p0 + 1) > BATCH_MAX_CELLS {
                self.toast(tf!("一次最多修改 {} 个单元格", "At most {} cells can be changed at once", fmt_num(BATCH_MAX_CELLS)), cx);
                return;
            }
            for r in r0..=r1 {
                let Some(raw) = tab.doc.order.get(r) else { continue };
                for c in &vis[p0..=p1] {
                    cells.push((raw, *c, grid[0][0].clone()));
                }
            }
            (r_end, p_end) = (r1, p1);
        } else {
            for (dr, row) in grid.iter().enumerate() {
                let r = r0 + dr;
                let Some(raw) = (r < n).then(|| tab.doc.order.get(r)).flatten() else {
                    clipped = true;
                    break;
                };
                for (dc, v) in row.iter().enumerate() {
                    let p = p0 + dc;
                    if p >= vis.len() {
                        clipped = true;
                        break;
                    }
                    cells.push((raw, vis[p], v.clone()));
                    p_end = p_end.max(p);
                }
                r_end = r;
                if cells.len() > BATCH_MAX_CELLS {
                    self.toast(tf!("一次最多修改 {} 个单元格", "At most {} cells can be changed at once", fmt_num(BATCH_MAX_CELLS)), cx);
                    return;
                }
            }
        }
        let area = ((r_end, vis[p_end]), (r0, vis[p0]));
        self.apply_batch(cells, area, if clipped { t("已粘贴（超出表格的部分已忽略）", "Pasted (content beyond the table was ignored)") } else { t("已粘贴", "Pasted") }, cx);
    }

    fn clear_selection_cells(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.edit_mode {
            self.toast(t("开启「编辑模式」后才能清空内容", "Turn on Edit mode to clear cells"), cx);
            return;
        }
        if self.editing.is_some() {
            self.commit_edit(window, cx);
        }
        self.commit_panel(cx);
        let Some(tab) = self.active_tab() else {
            return;
        };
        let vis = tab.doc.visible_cols();
        let Some((r0, r1, p0, p1)) = sel_rect(tab, &vis) else {
            return;
        };
        if (r1 - r0 + 1) * (p1 - p0 + 1) > BATCH_MAX_CELLS {
            self.toast(tf!("一次最多修改 {} 个单元格", "At most {} cells can be changed at once", fmt_num(BATCH_MAX_CELLS)), cx);
            return;
        }
        let mut cells = Vec::new();
        for r in r0..=r1 {
            let Some(raw) = tab.doc.order.get(r) else { continue };
            for c in &vis[p0..=p1] {
                cells.push((raw, *c, String::new()));
            }
        }
        let (anchor, cursor) = (tab.anchor, tab.selected);
        self.apply_batch(cells, (anchor.or(cursor).unwrap_or((r0, vis[p0])), cursor.unwrap_or((r0, vis[p0]))), t("已清空", "Cleared"), cx);
    }

    /// 选区变化时在后台统计（去抖 120ms），结果显示在状态栏。
    fn update_sel_stats(&mut self, cx: &mut Context<Self>) {
        let key = self.active_tab().and_then(|tab| {
            let vis = tab.doc.visible_cols();
            let (r0, r1, p0, p1) = sel_rect(tab, &vis)?;
            let cells = (r1 - r0 + 1) * (p1 - p0 + 1);
            (cells > 1 && cells <= STATS_MAX_CELLS).then(|| StatsKey {
                tab: tab.id,
                rows: (r0, r1),
                cols: vis[p0..=p1].to_vec(),
                revision: tab.doc.revision,
                view_gen: tab.view_gen,
            })
        });
        let Some(key) = key else {
            self.sel_stats = None;
            return;
        };
        if self.sel_stats.as_ref().map(|s| &s.0) == Some(&key) {
            return;
        }
        self.sel_stats = Some((key.clone(), None));
        let Some(tab) = self.active_tab() else {
            return;
        };
        let data = tab.doc.data.clone();
        let order = tab.doc.order.clone();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
            let still = this.update(cx, |this, _| this.sel_stats.as_ref().map(|s| &s.0) == Some(&key))?;
            if !still {
                return Ok(());
            }
            let k2 = key.clone();
            let st = cx
                .background_spawn(async move {
                    let (r0, r1) = k2.rows;
                    let raws = (r0..=r1).filter_map(|i| order.get(i)).filter_map(|li| data.row_id(li)).map(|id| id as usize);
                    let st = data::range_stats(&data, raws, &k2.cols);
                    if r1 - r0 > 20_000 {
                        data.release_all();
                    }
                    st
                })
                .await;
            this.update(cx, |this, cx| {
                if let Some(s) = this.sel_stats.as_mut() {
                    if s.0 == key {
                        s.1 = Some(st);
                        cx.notify();
                    }
                }
            })?;
            Ok::<_, anyhow::Error>(())
        })
        .detach_and_log_err(cx);
    }

    /// 右键单元格：点在选区外则改为选中该单元格，然后弹出菜单。
    fn open_cell_menu(&mut self, row: usize, col: usize, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        let inside = self.active_tab().map(|tab| {
            let vis = tab.doc.visible_cols();
            match (sel_rect(tab, &vis), vis.iter().position(|c| *c == col)) {
                (Some((r0, r1, p0, p1)), Some(p)) => row >= r0 && row <= r1 && p >= p0 && p <= p1,
                _ => false,
            }
        });
        if inside != Some(true) {
            self.select_cell(row, col, window, cx);
        }
        let vw = window.viewport_size().width.as_f32();
        let vh = window.viewport_size().height.as_f32();
        const W: f32 = 230.0;
        const H: f32 = 500.0;
        let px_x = if x + W + 8.0 > vw { x - W } else { x }.clamp(8.0, (vw - W - 8.0).max(8.0));
        let px_y = if y + H + 8.0 > vh { (vh - H - 8.0).max(8.0) } else { y };
        self.popup_pos = (px_x, px_y);
        self.popup = Some(Popup::Cell);
        cx.notify();
    }

    fn move_selection(&mut self, dr: isize, dc: isize, extend: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.active_tab() else {
            return;
        };
        let n = tab.doc.order.len();
        if n == 0 {
            return;
        }
        let cols = tab.doc.visible_cols();
        if cols.is_empty() {
            return;
        }
        let (r, c) = tab.selected.unwrap_or((0, cols[0]));
        let ci = cols.iter().position(|x| *x == c).unwrap_or(0) as isize;
        let nr = (r as isize + dr).clamp(0, n as isize - 1) as usize;
        let nci = (ci + dc).clamp(0, cols.len() as isize - 1) as usize;
        let nc = cols[nci];
        let scale = self.scale();
        let x0: f32 = cols[..nci].iter().map(|c| tab.doc.base_width(*c) * scale).sum();
        let x1 = x0 + tab.doc.base_width(nc) * scale;
        if let Some(tab) = self.active_tab_mut() {
            if extend {
                tab.anchor = tab.anchor.or(tab.selected);
            } else {
                tab.anchor = None;
            }
            tab.selected = Some((nr, nc));
            tab.scroll.scroll_to_item(nr, ScrollStrategy::Nearest);
            // 横向滚动到可见区域
            let base = tab.scroll.0.borrow().base_handle.clone();
            let off = base.offset();
            let vw = tab.viewport.get().map(|b| b.size.width.as_f32()).unwrap_or(0.0);
            let left = -off.x.as_f32();
            let mut nx = left;
            if x0 < left {
                nx = x0;
            } else if x1 > left + vw - self.num_w() - SB_W {
                nx = x1 - (vw - self.num_w() - SB_W);
            }
            if (nx - left).abs() > 0.5 {
                base.set_offset(point(-px(nx), off.y));
            }
        }
        self.focus_root(window, cx);
        cx.notify();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let mod_key = if cfg!(target_os = "macos") { m.platform } else { m.control };
        let key = ks.key.as_str();
        let search_focused = self.search_input.read(cx).focus_handle.is_focused(window);
        let count_focused = self.row_count_inputs.iter().any(|i| i.read(cx).focus_handle.is_focused(window));
        let editing_focused = self
            .editing
            .as_ref()
            .map(|e| e.input.read(cx).focus_handle.is_focused(window))
            .unwrap_or(false);
        let panel_focused = self.panel_focused(window, cx);

        if key == "escape" {
            if self.popup.is_some() {
                self.popup = None;
            } else if self.dialog.is_some() {
                self.dialog = None;
            } else if editing_focused {
                self.editing = None;
                self.focus_root(window, cx);
            } else if panel_focused {
                self.revert_panel(cx);
                self.focus_root(window, cx);
            } else if let Some(tab) = self.active_tab_mut() {
                if tab.anchor.is_some() {
                    // 先收起多选，再按一次取消选中
                    tab.anchor = None;
                } else {
                    tab.selected = None;
                }
            }
            cx.notify();
            return;
        }
        if mod_key && !m.shift && key.eq_ignore_ascii_case("f") {
            let handle = self.search_input.read(cx).focus_handle.clone();
            window.focus(&handle, cx);
            cx.stop_propagation();
            return;
        }
        // Ctrl+Tab / Ctrl+Shift+Tab 切换标签页，Ctrl+1…9 直达
        if m.control && key == "tab" && self.tabs.len() > 1 {
            let n = self.tabs.len();
            let ix = self.tabs.iter().position(|t| t.id == self.active).unwrap_or(0);
            let next = if m.shift { (ix + n - 1) % n } else { (ix + 1) % n };
            let id = self.tabs[next].id;
            self.switch_tab(id, window, cx);
            cx.stop_propagation();
            return;
        }
        if mod_key && !m.shift && key.len() == 1 && matches!(key.as_bytes()[0], b'1'..=b'9') {
            let k = (key.as_bytes()[0] - b'1') as usize;
            let ix = if key == "9" { self.tabs.len().saturating_sub(1) } else { k };
            if let Some(id) = self.tabs.get(ix).map(|t| t.id) {
                self.switch_tab(id, window, cx);
            }
            cx.stop_propagation();
            return;
        }
        if mod_key && !m.shift && key.eq_ignore_ascii_case("e") {
            self.toggle_edit_mode(window, cx);
            cx.stop_propagation();
            return;
        }
        if mod_key && key.eq_ignore_ascii_case("z") {
            if m.shift { self.redo(cx) } else { self.undo(cx) }
            cx.stop_propagation();
            return;
        }
        if mod_key && key.eq_ignore_ascii_case("y") {
            self.redo(cx);
            cx.stop_propagation();
            return;
        }
        if mod_key && key.eq_ignore_ascii_case("c") && !search_focused && !editing_focused && !panel_focused {
            self.copy_selection(if m.shift { CopyKind::WithHeader } else { CopyKind::Plain }, cx);
            cx.stop_propagation();
            return;
        }
        if search_focused || editing_focused || panel_focused || count_focused || self.dialog.is_some() {
            return;
        }
        if mod_key && key.eq_ignore_ascii_case("a") {
            self.select_all(cx);
            cx.stop_propagation();
            return;
        }
        if mod_key && key.eq_ignore_ascii_case("v") {
            self.paste(window, cx);
            cx.stop_propagation();
            return;
        }
        let sh = m.shift;
        match key {
            "down" => { self.move_selection(1, 0, sh, window, cx); cx.stop_propagation(); }
            "up" => { self.move_selection(-1, 0, sh, window, cx); cx.stop_propagation(); }
            "left" => { self.move_selection(0, -1, sh, window, cx); cx.stop_propagation(); }
            "right" => { self.move_selection(0, 1, sh, window, cx); cx.stop_propagation(); }
            "delete" | "backspace" => { self.clear_selection_cells(window, cx); cx.stop_propagation(); }
            "enter" => {
                if let Some(tab) = self.active_tab() {
                    if let Some((r, c)) = tab.selected {
                        if let Some(raw) = tab.doc.order.get(r) {
                            self.begin_edit(raw, c, window, cx);
                        }
                    }
                }
                cx.stop_propagation();
            }
            _ => {}
        }
    }

    fn toggle_edit_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_mode = !self.edit_mode;
        if !self.edit_mode {
            if self.editing.is_some() {
                self.commit_edit(window, cx);
                self.editing = None;
            }
            self.commit_panel(cx);
            self.panel = None;
            self.focus_root(window, cx);
        }
        cx.notify();
    }

    // ---- 预览面板编辑器 ----------------------------------------------

    /// 编辑模式下，预览面板应当编辑的单元格：(标签页, 原始行, 列)。
    fn panel_target(&self) -> Option<(u64, usize, usize)> {
        if !self.edit_mode {
            return None;
        }
        let tab = self.active_tab()?;
        let (r, c) = tab.selected?;
        let raw = tab.doc.order.get(r)?;
        if tab.doc.cell(r, c).len() > PANEL_EDIT_MAX {
            return None;
        }
        Some((tab.id, raw, c))
    }

    fn panel_dirty(&self, cx: &App) -> bool {
        self.panel.as_ref().map(|pe| pe.input.read(cx).text() != pe.base).unwrap_or(false)
    }

    fn panel_focused(&self, window: &Window, cx: &App) -> bool {
        self.panel
            .as_ref()
            .map(|pe| pe.input.read(cx).focus_handle.is_focused(window))
            .unwrap_or(false)
    }

    /// 把面板编辑器里未应用的修改写回文档（进入撤销历史）。
    fn commit_panel(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pe) = self.panel.as_mut() else {
            return false;
        };
        let text = pe.input.read(cx).text().to_string();
        if text == pe.base {
            return false;
        }
        let new = if pe.crlf { text.replace('\n', "\r\n") } else { text.clone() };
        let (tab_id, raw_row, col) = (pe.tab_id, pe.raw_row, pe.col);
        pe.base = text;
        pe.original = new.clone();
        if let Some(tab) = self.tab_mut(tab_id) {
            if tab.doc.set_cell(raw_row, col, new) {
                tab.doc.save_ms = None;
            }
        }
        cx.notify();
        true
    }

    fn revert_panel(&mut self, cx: &mut Context<Self>) {
        if let Some(pe) = &self.panel {
            let base = pe.base.clone();
            pe.input.update(cx, |i, cx| i.set_text(&base, cx));
            cx.notify();
        }
    }

    /// 每帧渲染前调用：让面板编辑器跟随当前选中单元格。
    /// 切换单元格 / 标签页 / 退出编辑模式时，自动应用上一个单元格的修改。
    fn sync_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.panel_target();
        let same = match (&self.panel, target) {
            (Some(pe), Some(t)) => (pe.tab_id, pe.raw_row, pe.col) == t,
            _ => false,
        };
        if same {
            // 撤销 / 重做 / 单元格内联编辑改了底层值，而面板未修改 → 刷新面板
            let pe = self.panel.as_ref().unwrap();
            let current = self
                .tabs
                .iter()
                .find(|t| t.id == pe.tab_id)
                .map(|t| t.doc.raw_cell(pe.raw_row, pe.col));
            if let Some(current) = current {
                if current != pe.original && pe.input.read(cx).text() == pe.base {
                    let crlf = current.contains("\r\n");
                    let base = if crlf { current.replace("\r\n", "\n") } else { current.clone() };
                    let input = pe.input.clone();
                    input.update(cx, |i, cx| i.set_text(&base, cx));
                    let pe = self.panel.as_mut().unwrap();
                    pe.original = current;
                    pe.base = base;
                    pe.crlf = crlf;
                }
            }
        } else {
            self.commit_panel(cx);
            self.panel = None;
            if let Some((tab_id, raw_row, col)) = target {
                let original = self.tab_mut(tab_id).map(|t| t.doc.raw_cell(raw_row, col)).unwrap_or_default();
                let crlf = original.contains("\r\n");
                let base = if crlf { original.replace("\r\n", "\n") } else { original.clone() };
                let init = base.clone();
                let input = cx.new(|cx| {
                    TextInput::new(t("（空单元格，直接输入内容）", "(Empty cell — start typing)"), &init, cx)
                        .with_font_size(14.0, 22.0)
                        .multiline()
                });
                cx.subscribe_in(&input, window, |this, _input, ev: &TextInputEvent, window, cx| match ev {
                    TextInputEvent::Submit => {
                        this.commit_panel(cx);
                        this.focus_root(window, cx);
                        cx.notify();
                    }
                    TextInputEvent::Cancel => {
                        this.revert_panel(cx);
                        this.focus_root(window, cx);
                        cx.notify();
                    }
                    TextInputEvent::Changed => cx.notify(),
                })
                .detach();
                self.panel = Some(PanelEdit { tab_id, raw_row, col, input, original, base, crlf });
            }
        }
        if self.focus_panel {
            self.focus_panel = false;
            if let Some(pe) = &self.panel {
                let handle = pe.input.read(cx).focus_handle.clone();
                pe.input.update(cx, |i, cx| i.move_cursor_to_end(cx));
                window.focus(&handle, cx);
            }
        }
    }

    /// 预览面板允许的最大高度：至少给表格留 3 行。
    fn detail_max_h(&self, window: &Window) -> f32 {
        let fixed = HEADER_H + TABS_H + TOOLBAR_H + GRID_HEAD_H + FOOTER_H;
        (window.viewport_size().height.as_f32() - fixed - self.row_h() * 3.0).max(DETAIL_MIN_H)
    }

    fn switch_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        if self.active != id {
            self.commit_edit(window, cx);
            self.active = id;
            self.popup = None;
            self.editing = None;
            let q = self.tab_mut(id).map(|t| t.doc.query.clone()).unwrap_or_default();
            let input = self.search_input.clone();
            input.update(cx, |i, cx| i.set_text(&q, cx));
        }
        cx.notify();
    }
}

impl Focusable for CsvViewer {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// ============================================================
// 渲染辅助
// ============================================================

fn btn_base(p: &Palette, active: bool) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .px(px(9.))
        .py(px(7.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(if active { p.bright } else { p.text })
        .hover(move |s| s.bg(p.hover).text_color(p.bright))
}

fn text_button(p: &Palette, id: SharedString, label: SharedString) -> gpui::Stateful<Div> {
    btn_base(p, false).id(id).text_size(px(14.)).child(label)
}

fn icon_only_button(p: &Palette, id: &'static str, name: &'static str, size: f32) -> gpui::Stateful<Div> {
    btn_base(p, false).id(id).child(icon_colored(name, size, p.text))
}

fn disabled<T: gpui::Styled>(d: T, off: bool) -> T {
    if off {
        d.opacity(0.36).cursor(CursorStyle::Arrow)
    } else {
        d
    }
}

/// macOS：标题栏空白处按下即拖动窗口、双击按系统设置缩放/最小化。
/// （macOS 后端不做窗口区域命中测试，window_control_area 在那里不生效。）
fn mac_drag(d: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    if !cfg!(target_os = "macos") {
        return d;
    }
    d.on_mouse_down(MouseButton::Left, |ev: &MouseDownEvent, window, _cx| {
        if ev.click_count >= 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

/// 行号列：一次自绘所有可见行的底色、边框与行号，保证与表格行严格对齐。
struct RowNumbers {
    p: Palette,
    oy: f32,
    row_h: f32,
    vh: f32,
    n: usize,
    selected_row: Option<usize>,
    rows_in: Option<(usize, usize)>,
    text_size: f32,
    /// 正在被拖动排序的行（显示行号）
    drag_from: Option<usize>,
}

struct RowNumbersPrepaint {
    lines: Vec<(gpui::ShapedLine, f32, f32)>,
    /// 第一可见行的顶部偏移（相对容器顶部），之后每行依次加 row_h。
    /// 不能直接算 ix * row_h：行号上千万时 ix * row_h 是 5 亿量级，f32 只能精确到 32 的倍数，
    /// 行号就会挤成几行、与表格错位（表格列表内部按 f64 计算行位置）。
    first_top: f32,
    row_h: f32,
    p: Palette,
    first: usize,
    last: usize,
}

impl gpui::Element for RowNumbers {
    type RequestLayoutState = ();
    type PrepaintState = RowNumbersPrepaint;

    fn id(&self) -> Option<gpui::ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (gpui::LayoutId, ()) {
        let mut style = gpui::Style::default();
        style.size.width = gpui::relative(1.).into();
        style.size.height = gpui::relative(1.).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        _request_layout: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) -> RowNumbersPrepaint {
        let first = ((-self.oy) / self.row_h).floor().max(0.0) as usize;
        let last = (((-self.oy) + self.vh) / self.row_h).ceil().min(self.n as f32) as usize;
        let first_top = (first as f64 * self.row_h as f64 + self.oy as f64) as f32;
        let style = window.text_style();
        let font = style.font();
        let font_size = px(self.text_size);
        let w = bounds.size.width.as_f32();
        let mut lines = Vec::with_capacity(last.saturating_sub(first));
        for ix in first..last {
            let is_cur = self.selected_row == Some(ix)
                || matches!(self.rows_in, Some((r0, r1)) if ix >= r0 && ix <= r1);
            let color = if is_cur { self.p.accent } else { self.p.muted };
            let text = SharedString::from((ix + 1).to_string());
            let run = gpui::TextRun {
                len: text.len(),
                font: font.clone(),
                color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let line = window.text_system().shape_line(text, font_size, &[run], None);
            let x = (w - line.width.as_f32()) / 2.0;
            lines.push((line, x, first_top + (ix - first) as f32 * self.row_h));
        }
        RowNumbersPrepaint { lines, first_top, row_h: self.row_h, p: self.p, first, last }
    }

    fn paint(
        &mut self,
        _id: Option<&gpui::GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: gpui::Bounds<Pixels>,
        _request_layout: &mut (),
        prepaint: &mut RowNumbersPrepaint,
        window: &mut Window,
        cx: &mut App,
    ) {
        let p = prepaint.p;
        let lh = px(prepaint.row_h);
        let line_h = window.line_height();
        for ix in prepaint.first..prepaint.last {
            let is_cur = self.selected_row == Some(ix)
                || matches!(self.rows_in, Some((r0, r1)) if ix >= r0 && ix <= r1);
            let top = bounds.top() + px(prepaint.first_top + (ix - prepaint.first) as f32 * prepaint.row_h);
            let cell = gpui::Bounds::new(point(bounds.left(), top), size(bounds.size.width, lh));
            let bg = if self.drag_from == Some(ix) {
                p.tint
            } else if is_cur {
                p.sel_head
            } else {
                p.chrome
            };
            window.paint_quad(gpui::fill(cell, bg));
            // 行底分隔线 1px（与表格行边框同色）
            window.paint_quad(gpui::fill(
                gpui::Bounds::new(point(bounds.left(), top + lh - px(1.)), size(bounds.size.width, px(1.))),
                p.line,
            ));
        }
        // 右侧分隔线
        window.paint_quad(gpui::fill(
            gpui::Bounds::new(point(bounds.right() - px(1.), bounds.top()), size(px(1.), bounds.size.height)),
            p.line,
        ));
        for (line, x, top) in std::mem::take(&mut prepaint.lines) {
            let y = bounds.top() + px(top) + (lh - line_h) / 2.0;
            let _ = line.paint(point(bounds.left() + px(x), y), line_h, gpui::TextAlign::Left, None, window, cx);
        }
    }
}

/// 切换深 / 浅主题，立即生效并记住选择（下次启动沿用）。
fn toggle_theme(cx: &mut Context<CsvViewer>) {
    let mut t = cx.theme();
    t.toggle();
    crate::settings::save_theme(t.light);
    cx.set_global(t);
    cx.notify();
}

/// 统计数字显示：整数加千分位，小数最多 4 位。
fn fmt_f64(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e15 {
        let s = fmt_num(v.abs() as usize);
        return if v < 0.0 { format!("-{s}") } else { s };
    }
    let s = format!("{v:.4}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

fn sep(p: &Palette) -> impl IntoElement {
    div().h(px(13.)).border_l_1().border_color(p.border).mx(px(3.))
}

fn fmt_num(n: usize) -> String {
    let s = n.to_string();
    let mut out = String::with_capacity(s.len() + s.len() / 3);
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

fn column_icon(label: &str, col: usize, demo: bool) -> &'static str {
    if demo {
        return match col {
            0 => "hash",
            1 => "calendar",
            2 => "tags",
            5 => "dashed",
            6 => "clock",
            _ => "type",
        };
    }
    let l = label.to_lowercase();
    if l.contains("id") || l.contains("编号") || l.contains("序号") {
        "hash"
    } else if l.contains("time") || l.contains("date") || l.contains("时间") || l.contains("日期") {
        "calendar"
    } else if l.contains("tag") || l.contains("type") || l.contains("status") || l.contains("category") || l.contains("类别") || l.contains("状态") {
        "tags"
    } else {
        "type"
    }
}

fn channel_color(name: &str, p: &Palette) -> gpui::Hsla {
    match name {
        "iOS" => p.purple,
        "Android" => p.green,
        "微信小程序" | "WeChat Mini Program" => p.gold,
        _ => p.blue,
    }
}

fn status_color(name: &str, p: &Palette) -> gpui::Hsla {
    match name {
        "处理中" | "In Progress" => p.blue,
        "待跟进" | "Pending" => p.gold,
        _ => p.green,
    }
}

// ============================================================
// Render
// ============================================================

impl Render for CsvViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let p = theme.palette;
        let dropping = cx.has_active_drag();
        if self.pending_focus {
            self.pending_focus = false;
            window.focus(&self.focus, cx);
        }
        if self.pending_modal_focus {
            self.pending_modal_focus = false;
            let h = self.modal_input.read(cx).focus_handle.clone();
            window.focus(&h, cx);
        }
        self.sync_panel(window, cx);
        self.update_sel_stats(cx);
        // 任务栏 / Alt+Tab 显示的窗口标题：当前文件名
        let title = match self.active_tab() {
            Some(t) => format!("{} - RustCSV", t.doc.data.name),
            None => "RustCSV".to_string(),
        };
        if title != self.win_title {
            window.set_window_title(&title);
            self.win_title = title;
        }
        // 活动标签页变化时，标签栏自动滚动到可见
        if self.scrolled_tab != self.active {
            self.scrolled_tab = self.active;
            self.tab_scroll_frames = 2;
        }
        if self.tab_scroll_frames > 0 {
            self.tab_scroll_frames -= 1;
            if let Some(ix) = self.tabs.iter().position(|t| t.id == self.active) {
                self.tabs_scroll.scroll_to_item(ix);
            }
            if self.tab_scroll_frames > 0 {
                window.request_animation_frame();
            }
        }

        let mut root = div()
            .id("root")
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(p.bg)
            .text_color(p.text)
            .font_family(UI_FONT)
            .text_size(px(14.))
            .key_context("RustCSV")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &OpenFile, _w, cx| this.open_file_dialog(cx)))
            .on_action(cx.listener(|this, _: &SaveFile, w, cx| this.save_file(w, cx)))
            .on_action(cx.listener(|this, _: &SaveAs, w, cx| this.save_as_dialog(w, cx)))
            .on_action(cx.listener(|this, _: &Undo, _w, cx| this.undo(cx)))
            .on_action(cx.listener(|this, _: &ToggleLanguage, _w, cx| this.toggle_language(cx)))
            // macOS 菜单栏「编辑」里的复制 / 粘贴 / 全选（焦点在输入框时由输入框自己处理）
            .on_action(cx.listener(|this, _: &input::Copy, _w, cx| this.copy_selection(CopyKind::Plain, cx)))
            .on_action(cx.listener(|this, _: &input::Paste, w, cx| this.paste(w, cx)))
            .on_action(cx.listener(|this, _: &input::SelectAll, _w, cx| this.select_all(cx)))
            .on_action(cx.listener(|this, _: &Redo, _w, cx| this.redo(cx)))
            .on_action(cx.listener(|this, _: &ToggleEditMode, w, cx| this.toggle_edit_mode(w, cx)))
            .on_action(cx.listener(|this, _: &FocusSearch, w, cx| {
                let h = this.search_input.read(cx).focus_handle.clone();
                w.focus(&h, cx);
            }))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, w, cx| this.on_key_down(ev, w, cx)))
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, w, cx| {
                // 兜底：窗口级拖动监听在按下后的下一帧才注册，这之前的移动在这里处理
                if (this.row_drag.is_some() || this.col_drag.is_some()) && this.on_drag_move(ev, cx) {
                    return;
                }
                if let Some(mode) = this.drag_sel {
                    if ev.pressed_button == Some(MouseButton::Left) {
                        this.on_drag_select(mode, ev, cx);
                        return;
                    }
                    this.drag_sel = None;
                }
                if this.sb_drag.is_some() {
                    this.on_sb_drag(ev, cx);
                    return;
                }
                if let Some((y0, h0)) = this.detail_drag {
                    let max = this.detail_max_h(w);
                    this.detail_h = (h0 + y0 - ev.position.y.as_f32()).clamp(DETAIL_MIN_H, max);
                    cx.notify();
                    return;
                }
                if let Some(resize) = &this.col_resize {
                    let col = resize.col;
                    let w = (resize.start_w + ev.position.x.as_f32() - resize.start_x).max(95.0);
                    if let Some(tab) = this.active_tab_mut() {
                        tab.doc.set_width(col, w);
                    }
                    cx.notify();
                    return;
                }
                let dropping = cx.has_active_drag();
                if dropping != this.drop_hover {
                    this.drop_hover = dropping;
                    cx.notify();
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _ev: &MouseUpEvent, _w, cx| {
                let mut dirty = false;
                // 兜底：快速点击时抬起可能早于窗口级监听注册，这里结束拖动、清掉状态
                if this.row_drag.is_some() || this.col_drag.is_some() {
                    this.on_drag_up(cx);
                    dirty = true;
                }
                if this.sb_drag.take().is_some() {
                    dirty = true;
                }
                if this.col_resize.take().is_some() {
                    dirty = true;
                }
                if this.detail_drag.take().is_some() {
                    dirty = true;
                }
                this.drag_sel = None;
                if dirty {
                    cx.notify();
                }
            }))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _ev: &MouseUpEvent, _w, cx| {
                let mut dirty = false;
                // 兜底：快速点击时抬起可能早于窗口级监听注册，这里结束拖动、清掉状态
                if this.row_drag.is_some() || this.col_drag.is_some() {
                    this.on_drag_up(cx);
                    dirty = true;
                }
                if this.sb_drag.take().is_some() {
                    dirty = true;
                }
                if this.col_resize.take().is_some() {
                    dirty = true;
                }
                if this.detail_drag.take().is_some() {
                    dirty = true;
                }
                this.drag_sel = None;
                if dirty {
                    cx.notify();
                }
            }))
            .on_drop::<ExternalPaths>(cx.listener(|this, paths: &ExternalPaths, _w, cx| {
                this.drop_hover = false;
                for path in paths.paths() {
                    this.open_path(path.clone(), cx);
                }
            }))
            .on_file_drop_exit(cx.listener(|this, _ev, _w, cx| {
                if this.drop_hover {
                    this.drop_hover = false;
                    cx.notify();
                }
            }));

        root = root.child(self.render_header(&p, window, cx));

        if self.tabs.is_empty() {
            root = root.child(self.render_empty(&p, cx));
        } else {
            let detail_h = if self.active_tab().and_then(|t| t.selected).is_some() {
                self.detail_h.clamp(DETAIL_MIN_H, self.detail_max_h(window))
            } else {
                0.0
            };
            root = root
                .child(self.render_tabs(&p, cx))
                .child(self.render_toolbar(&p, cx))
                .child(self.render_table(window, detail_h, cx));
            if detail_h > 0.0 {
                root = root.child(self.render_detail_panel(&p, detail_h, window, cx));
            }
            root = root.child(self.render_footer(&p, cx));
        }

        if self.popup.is_some() {
            root = root.child(self.render_popup_layer(&p, cx));
        }
        if let Some(dialog) = self.dialog.clone() {
            root = root.child(self.render_dialog(&p, &dialog, cx));
        }
        // 行 / 列拖动：注册窗口级（捕获阶段）鼠标监听，鼠标移到任何位置都能跟踪
        if self.row_drag.is_some() || self.col_drag.is_some() {
            let view = cx.entity().downgrade();
            let active = self.row_drag.is_some_and(|d| d.active) || self.col_drag.is_some_and(|d| d.active);
            root = root.child(
                div().absolute().inset_0().child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |_, _, window, _cx| {
                            if active {
                                window.set_window_cursor_style(CursorStyle::ClosedHand);
                            }
                            let v = view.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _w, cx| {
                                if phase != gpui::DispatchPhase::Capture {
                                    return;
                                }
                                let swallow = v.update(cx, |this, cx| this.on_drag_move(ev, cx)).unwrap_or(false);
                                if swallow {
                                    cx.stop_propagation();
                                }
                            });
                            let v = view.clone();
                            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _w, cx| {
                                if phase != gpui::DispatchPhase::Capture || ev.button != MouseButton::Left {
                                    return;
                                }
                                let swallow = v.update(cx, |this, cx| this.on_drag_up(cx)).unwrap_or(false);
                                if swallow {
                                    cx.stop_propagation();
                                }
                            });
                        },
                    )
                    .size_full(),
                ),
            );
            // 跟随光标的提示
            if let Some(label) = self.drag_label() {
                let (x, y) = self.row_drag.filter(|d| d.active).map(|d| d.cur).or(self.col_drag.filter(|d| d.active).map(|d| d.cur)).unwrap_or((0.0, 0.0));
                root = root.child(
                    div()
                        .absolute()
                        .left(px(x + 16.0))
                        .top(px(y + 12.0))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(p.primary_bg)
                        .text_color(p.primary_text)
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .shadow(vec![gpui::BoxShadow::new(px(0.), px(4.), p.shadow).blur_radius(px(12.))])
                        .child(label),
                );
            }
        }
        if dropping || self.drop_hover {
            root = root.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_3()
                    .bg(mix(p.bg, gpui::transparent_black(), 0.15))
                    .border_2()
                    .border_color(p.accent)
                    .child(logo(56.))
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.bright)
                            .child(t("松开鼠标即可打开 CSV", "Drop to open CSV")),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(p.muted)
                            .child(t("文件仅在本机后台解析，不会上传", "Files are parsed locally and never uploaded")),
                    ),
            );
        }
        root
    }
}

impl CsvViewer {
    fn render_header(&self, p: &Palette, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().flex().items_center().gap(px(8.)).ml(px(16.));
        for (popup, label) in [
            (Popup::File, t("文件", "File")),
            (Popup::Edit, t("编辑", "Edit")),
            (Popup::View, t("视图", "View")),
            (Popup::Help, t("帮助", "Help")),
        ] {
            let active = self.popup_matches(&popup);
            let pop = popup.clone();
            nav = nav.child(
                btn_base(p, active)
                    .id(SharedString::from(format!("nav-{label}")))
                    .px(px(12.))
                    .occlude()
                    .child(label)
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        let pos = ev.position();
                        this.toggle_popup(pop.clone(), pos.x.as_f32() - 8.0, pos.y.as_f32() + 6.0, false, w, cx);
                    })),
            );
        }

        // 系统标题栏已隐藏：整条头部即标题栏（拖动移动、双击最大化），右侧自绘窗口按钮。
        let mac = cfg!(target_os = "macos");
        let caption = |id: &'static str, icon: &'static str, area: WindowControlArea, close: bool| {
            let fg = p.text;
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .w(px(46.))
                .h_full()
                .flex_none()
                .occlude()
                .window_control_area(area)
                .text_color(fg)
                .when(close, |d| d.hover(|s| s.bg(gpui::rgb(0xe81123)).text_color(gpui::white())))
                .when(!close, move |d| d.hover(move |s| s.bg(p.hover)))
                .child(
                    gpui::svg()
                        .data(crate::icons::svg_of(icon).as_bytes())
                        .w(px(10.))
                        .h(px(10.))
                        .text_color(fg),
                )
        };
        let maximized = window.is_maximized();
        let captions = div()
            .flex()
            .h_full()
            .ml(px(12.))
            .child(caption("win-min", "win-min", WindowControlArea::Min, false))
            .child(caption(
                "win-max",
                if maximized { "win-restore" } else { "win-max" },
                WindowControlArea::Max,
                false,
            ))
            .child(caption("win-close", "win-close", WindowControlArea::Close, true));

        div()
            .id("titlebar")
            .flex()
            .items_center()
            .h(px(HEADER_H))
            .flex_none()
            .pl(px(if mac { 84. } else { 18. }))
            .pr(px(if mac { 20. } else { 0. }))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.line)
            .window_control_area(WindowControlArea::Drag)
            .child(
                mac_drag(div().id("title-logo"))
                    .flex()
                    .items_center()
                    .h_full()
                    .gap(px(10.))
                    .mr(px(12.))
                    .child(logo(26.))
                    .child(
                        div()
                            .text_size(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(p.bright)
                            .child("RustCSV"),
                    ),
            )
            .child(nav)
            // 中间空白：Windows 由上面的 window_control_area 处理拖动；macOS 需要显式发起
            .child(mac_drag(div().id("title-drag")).flex_1().h_full())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .child(
                        // 语言切换：显示「将要切换到的语言」
                        btn_base(p, false)
                            .id("lang-btn")
                            .occlude()
                            .gap(px(5.))
                            .px(px(8.))
                            .text_size(px(12.5))
                            .text_color(p.muted)
                            .child(icon_colored("languages", 16., p.muted))
                            .child(if i18n::is_en() { "中文" } else { "EN" })
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.toggle_language(cx))),
                    )
                    .child(
                        icon_only_button(p, "theme-btn", if cx.theme().light { "moon" } else { "sun" }, 18.)
                            .occlude()
                            .on_click(cx.listener(|_this, _ev: &ClickEvent, _w, cx| toggle_theme(cx))),
                    )
                    .child(
                        icon_only_button(p, "settings-btn", "settings", 18.)
                            .occlude()
                            .on_click(cx.listener(|this, ev: &ClickEvent, w, cx| {
                                let pos = ev.position();
                                this.toggle_popup(Popup::Settings, pos.x.as_f32() - POPUP_W + 16.0, pos.y.as_f32() + 10.0, true, w, cx);
                            })),
                    )
                    .child(div().h(px(17.)).border_l_1().border_color(p.border).mx(px(12.)))
                    .child(
                        div()
                            .id("open-btn")
                            .occlude()
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(px(8.))
                            .px(px(14.))
                            .py(px(6.))
                            .rounded(px(7.))
                            .bg(p.primary_bg)
                            .text_color(p.primary_text)
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(move |s| s.bg(p.primary_hover))
                            .child(icon_colored("folder", 16., p.primary_text))
                            .child(t("打开文件", "Open File"))
                            .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.open_file_dialog(cx))),
                    ),
            )
            .when(!mac, |d| d.child(captions))
    }

    fn popup_matches(&self, popup: &Popup) -> bool {
        matches!(
            (&self.popup, popup),
            (Some(Popup::File), Popup::File)
                | (Some(Popup::Edit), Popup::Edit)
                | (Some(Popup::View), Popup::View)
                | (Some(Popup::Help), Popup::Help)
                | (Some(Popup::Settings), Popup::Settings)
                | (Some(Popup::Columns), Popup::Columns)
                | (Some(Popup::Tabs), Popup::Tabs)
        )
    }

    fn toggle_popup(&mut self, popup: Popup, x: f32, y: f32, right_align: bool, window: &Window, cx: &mut Context<Self>) {
        if self.popup_matches(&popup) {
            self.popup = None;
        } else {
            let w = window.viewport_size().width.as_f32();
            let h = window.viewport_size().height.as_f32();
            let pw = match popup {
                Popup::Columns => 230.0,
                Popup::Tabs => 300.0,
                Popup::Head(_) => 280.0,
                Popup::Row(_) => 280.0,
                _ => POPUP_W,
            };
            let px_x = if right_align { x.min(w - pw - 8.0) } else { x }.clamp(8.0, (w - pw - 8.0).max(8.0));
            let px_y = y.clamp(8.0, (h - 60.0).max(8.0));
            self.popup_pos = (px_x, px_y);
            self.popup = Some(popup);
        }
        cx.notify();
    }

    fn render_empty(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex_1()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_5()
            .child(logo(48.))
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(p.bright).child("RustCSV"))
            .child(
                div()
                    .id("empty-open")
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(16.))
                    .py(px(8.))
                    .rounded(px(7.))
                    .bg(p.primary_bg)
                    .text_color(p.primary_text)
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(move |s| s.bg(p.primary_hover))
                    .child(icon_colored("folder", 16., p.primary_text))
                    .child(t("打开文件", "Open File"))
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.open_file_dialog(cx))),
            )
            .child(div().text_size(px(13.)).text_color(p.muted).child(t("拖放 CSV 文件到此处", "Drop CSV files here")))
    }

    fn render_tabs(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        // 标签过多时横向滚动（滚轮即可），活动标签自动滚入视野；右侧固定「‹ › + 全部」按钮。
        let mut strip = div()
            .id("tab-strip")
            .flex()
            .items_stretch()
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_x_scroll()
            .track_scroll(&self.tabs_scroll);
        for tab in &self.tabs {
            let id = tab.id;
            let chosen = id == self.active;
            let name = tab.doc.data.name.clone();
            let dirty = tab.doc.is_dirty();
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("tab-{id}")))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h_full()
                    .flex_shrink_0()
                    .min_w(px(130.))
                    .max_w(px(260.))
                    .pl(px(20.))
                    .pr(px(11.))
                    .border_r_1()
                    .border_color(p.line)
                    .text_size(px(13.))
                    .cursor_pointer()
                    .text_color(if chosen { p.bright } else { p.muted })
                    .bg(if chosen { p.chrome } else { p.deep })
                    .when(chosen, |d| d.shadow(vec![gpui::BoxShadow::new(px(0.), px(2.), p.accent).inset()]))
                    .hover(move |s| s.text_color(p.bright))
                    .on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| this.switch_tab(id, w, cx)))
                    .child(div().text_color(p.accent).child(icon_colored("file", 16., p.accent)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(format!("{name}{}", if dirty { " *" } else { "" })),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("tab-x-{id}")))
                            .p(px(4.))
                            .ml(px(6.))
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(p.muted)
                            .hover(move |s| s.bg(p.hover).text_color(p.bright))
                            .child(icon_colored("x", 14., p.muted))
                            .on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                this.request_close_tab(id, w, cx);
                            })),
                    ),
            );
        }
        let max_x = self.tabs_scroll.max_offset().x.as_f32();
        let off_x = -self.tabs_scroll.offset().x.as_f32();
        let overflow = max_x > 0.5;
        let nudge = |id: &'static str, icon: &'static str, dir: f32, enabled: bool| {
            let handle = self.tabs_scroll.clone();
            disabled(
                btn_base(p, false)
                    .id(id)
                    .px(px(6.))
                    .text_color(p.muted)
                    .child(icon_colored(icon, 16., p.muted)),
                !enabled,
            )
            .on_click(cx.listener(move |_this, _ev: &ClickEvent, _w, cx| {
                let off = handle.offset();
                let max = handle.max_offset().x.as_f32();
                let nx = (-off.x.as_f32() + dir * 240.0).clamp(0.0, max);
                handle.set_offset(point(px(-nx), off.y));
                cx.notify();
            }))
        };
        let n_tabs = self.tabs.len();
        let tools = div()
            .flex()
            .items_center()
            .flex_none()
            .gap(px(2.))
            .px(px(6.))
            .when(overflow, |d| {
                d.border_l_1()
                    .border_color(p.line)
                    .shadow(vec![gpui::BoxShadow::new(px(-8.), px(0.), p.shadow).blur_radius(px(10.))])
                    .child(nudge("tab-prev", "chevron-left", -1.0, off_x > 0.5))
                    .child(nudge("tab-next", "chevron-right", 1.0, off_x < max_x - 0.5))
            })
            .child(
                btn_base(p, false)
                    .id("tab-add")
                    .px(px(7.))
                    .text_color(p.muted)
                    .child(icon_colored("plus", 18., p.muted))
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.open_file_dialog(cx))),
            )
            .when(n_tabs > 1, |d| {
                d.child(
                    btn_base(p, matches!(self.popup, Some(Popup::Tabs)))
                        .id("tab-all")
                        .gap(px(4.))
                        .px(px(8.))
                        .text_size(px(12.))
                        .text_color(p.muted)
                        .child(format!("{n_tabs}"))
                        .child(icon_colored("chevron-down", 14., p.muted))
                        .on_click(cx.listener(|this, ev: &ClickEvent, w, cx| {
                            let pos = ev.position();
                            this.toggle_popup(Popup::Tabs, pos.x.as_f32() - 300.0 + 20.0, pos.y.as_f32() + 12.0, true, w, cx);
                        })),
                )
            });
        div()
            .flex()
            .items_stretch()
            .h(px(TABS_H))
            .flex_none()
            .bg(p.deep)
            .border_b_1()
            .border_color(p.line)
            .child(strip)
            .child(tools)
    }

    fn render_toolbar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = self.active_tab();
        let (has_filter, has_sort, can_undo, can_redo, editable, dirty, saving, has_doc, filtered) = match tab {
            Some(t) => (
                !t.doc.filter_text.trim().is_empty(),
                t.doc.is_sorted(),
                t.doc.can_undo(),
                t.doc.can_redo(),
                self.edit_mode,
                t.doc.is_dirty(),
                t.saving,
                true,
                t.doc.is_filtered(),
            ),
            None => (false, false, false, false, self.edit_mode, false, false, false, false),
        };
        let filter_label = if has_filter { t("筛选 · 1", "Filter · 1") } else { t("筛选", "Filter") };

        let search_box = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(36.))
            .w(px(300.))
            .mr(px(6.))
            .pl(px(12.))
            .pr(px(10.))
            .rounded(px(7.))
            .bg(p.deep)
            .border_1()
            .border_color(p.border)
            .text_color(p.muted)
            .child(icon_colored("search", 16., p.muted))
            .child(self.search_input.clone())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(p.border)
                    .bg(p.head)
                    .text_size(px(11.))
                    .text_color(p.muted)
                    .child(format!("{MOD} F")),
            );

        let left = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .child(search_box)
            .child(
                btn_base(p, has_filter)
                    .id("tb-filter")
                    .when(has_filter, |d| d.text_color(p.accent))
                    .child(icon_colored("funnel", 16., p.text))
                    .child(div().text_size(px(14.)).child(filter_label))
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                        let tab = this.active_tab();
                        let col = tab.and_then(|t| t.doc.filter_col).unwrap_or(0);
                        let text = tab.map(|t| t.doc.filter_text.clone()).unwrap_or_default();
                        this.open_dialog(Dialog::Filter { col, text }, cx);
                    })),
            )
            .child(
                btn_base(p, has_sort)
                    .id("tb-sort")
                    .when(has_sort, |d| d.text_color(p.accent))
                    .child(icon_colored("arrow-up-down", 16., p.text))
                    .child(div().text_size(px(14.)).child(t("排序", "Sort")))
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                        let tab = this.active_tab();
                        let col = tab.and_then(|t| t.doc.sort_col).unwrap_or(0);
                        let desc = tab.map(|t| t.doc.sort_desc).unwrap_or(false);
                        this.open_dialog(Dialog::Sort { col, desc }, cx);
                    })),
            )
            .child(
                btn_base(p, self.popup_matches(&Popup::Columns))
                    .id("tb-cols")
                    .child(icon_colored("columns", 16., p.text))
                    .child(div().text_size(px(14.)).child(t("列管理", "Columns")))
                    .on_click(cx.listener(|this, ev: &ClickEvent, w, cx| {
                        let pos = ev.position();
                        this.toggle_popup(Popup::Columns, pos.x.as_f32() - 8.0, pos.y.as_f32() + 6.0, false, w, cx);
                    })),
            )
            .when(has_doc && filtered, |d| {
                d.child(
                    btn_base(p, false)
                        .id("tb-export")
                        .border_1()
                        .border_color(p.accent)
                        .text_color(p.accent)
                        .child(icon_colored("download", 16., p.accent))
                        .child(div().text_size(px(14.)).child(t("导出筛选结果", "Export Filtered")))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.export_filtered(cx))),
                )
            });

        let right = div()
            .ml_auto()
            .flex()
            .items_center()
            .gap(px(2.))
            .child(
                disabled(icon_only_button(p, "tb-undo", "undo", 18.), !can_undo)
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.undo(cx))),
            )
            .child(
                disabled(icon_only_button(p, "tb-redo", "redo", 18.), !can_redo)
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| this.redo(cx))),
            )
            .child(div().h(px(17.)).border_l_1().border_color(p.border).mx(px(12.)))
            .child(
                btn_base(p, false)
                    .id("tb-editmode")
                    .child(div().text_size(px(14.)).child(t("编辑模式", "Edit Mode")))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .w(px(30.))
                            .h(px(17.))
                            .p(px(3.))
                            .rounded(px(12.))
                            .bg(if editable { p.accent } else { p.border })
                            .child(
                                div()
                                    .w(px(11.))
                                    .h(px(11.))
                                    .rounded(px(6.))
                                    .ml(if editable { px(13.) } else { px(0.) })
                                    .bg(if editable { p.deep } else { p.bright }),
                            ),
                    )
                    .on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| this.toggle_edit_mode(w, cx))),
            )
            .child(
                disabled(
                    btn_base(p, false)
                        .id("tb-save-as")
                        .px(px(10.))
                        .py(px(7.))
                        .ml(px(12.))
                        .border_1()
                        .border_color(p.border)
                        .child(icon_colored("copy", 15., p.text))
                        .child(div().text_size(px(14.)).child(t("另存为", "Save As"))),
                    !has_doc || saving || tab.map(|t| t.loading.is_some()).unwrap_or(false),
                )
                .on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| this.save_as_dialog(w, cx))),
            )
            .child(
                disabled(
                    div()
                        .id("tb-save")
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .px(px(14.))
                        .py(px(7.))
                        .ml(px(6.))
                        .rounded(px(6.))
                        .bg(p.head)
                        .border_1()
                        .border_color(p.border)
                        .text_color(p.text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.hover).text_color(p.bright))
                        .child(icon_colored("save", 16., p.text))
                        .child(if saving { t("保存中", "Saving") } else { t("保存", "Save") }),
                    !has_doc || saving,
                )
                .when(dirty, |d| d.text_color(p.accent))
                .on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| this.save_file(w, cx))),
            );

        div()
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(TOOLBAR_H))
            .flex_none()
            .px(px(20.))
            .bg(p.chrome)
            .border_b_1()
            .border_color(p.line)
            .child(left)
            .child(right)
    }

    fn render_table(&mut self, window: &mut Window, detail_h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let p = cx.theme().palette;
        let vp_size = window.viewport_size();
        let vp_top = HEADER_H + TABS_H + TOOLBAR_H + GRID_HEAD_H;
        let vp_h = (vp_size.height.as_f32() - vp_top - FOOTER_H - detail_h).max(0.0);
        let vp = Bounds::new(point(px(0.0), px(vp_top)), size(vp_size.width, px(vp_h)));
        tab.viewport.set(Some(vp));
        // 滚轮事件会先把偏移量改到合法范围之外（例如顶部继续上滚得到正值），
        // 列表要到自己布局时才收回；行号列 / 表头 / 滚动条却在此刻读取偏移量，
        // 于是会错位。这里先统一收敛到合法范围并写回，所有部件读到同一个值。
        {
            let (_, _, _, _, max_x, max_y) = self.scroll_metrics();
            let handle = tab.scroll.0.borrow().base_handle.clone();
            let o = handle.offset();
            let x = o.x.as_f32().clamp(-max_x, 0.0);
            let y = o.y.as_f32().clamp(-max_y, 0.0);
            if x != o.x.as_f32() || y != o.y.as_f32() {
                handle.set_offset(point(px(x), px(y)));
            }
        }

        let row_h = self.row_h();
        let scale = self.scale();
        let vw = vp_size.width.as_f32();
        let n_rows = tab.doc.order.len();
        let cols = tab.doc.visible_cols();
        let widths: Vec<f32> = cols.iter().map(|c| tab.doc.base_width(*c) * scale).collect();
        let content_w: f32 = widths.iter().sum::<f32>();
        let num_w = self.num_w();
        let row_w: f32 = (content_w + num_w).max(vw - SB_W);
        let offset = tab.scroll.0.borrow().base_handle.offset();
        let h_off = offset.x.as_f32();
        let tab_id = tab.id;
        let is_demo = tab.doc.data.path.is_none();
        let selected = tab.selected;
        // 多选矩形（单格时为 None，不画区域底色）
        let sel_area = sel_rect(tab, &cols).filter(|(r0, r1, p0, p1)| r1 > r0 || p1 > p0);
        let editing = self.editing.as_ref().map(|e| (e.raw_row, e.col, e.input.clone()));
        let edit_mode = self.edit_mode;
        let dirty_cells = tab.doc.edited_cells();
        let is_filtered = tab.doc.is_filtered();
        let scroll_handle = tab.scroll.clone();
        let labels: Vec<String> = cols.iter().map(|c| tab.doc.label(*c)).collect();
        let sorted_col = tab.doc.sort_col;
        let sort_desc = tab.doc.sort_desc;
        let row_drop_y = self
            .row_drag
            .filter(|d| d.active && d.tab == tab_id)
            .map(|d| (offset.y.as_f32() as f64 + d.target as f64 * row_h as f64) as f32);
        let col_drag = self.col_drag.filter(|d| d.active && d.tab == tab_id);
        let col_dragging = col_drag.map(|d| d.col);
        // 拖动表头时的插入指示线位置（相对表格左边）
        let col_drop_x = col_drag.map(|d| num_w + h_off + widths[..d.target.min(widths.len())].iter().sum::<f32>());

        // ---- 表头 ----
        let mut header_cells = div()
            .absolute()
            .top_0()
            .left(px(num_w + h_off))
            .flex()
            .h(px(GRID_HEAD_H));
        for (i, col) in cols.iter().enumerate() {
            let col = *col;
            let label = labels[i].clone();
            let sorted = sorted_col == Some(col);
            let icon_name = column_icon(&label, col, is_demo);
            let w = widths[i];
            header_cells = header_cells.child(
                div()
                    .id(SharedString::from(format!("head-{col}")))
                    .relative()
                    .flex()
                    .items_center()
                    .w(px(w))
                    .h_full()
                    .flex_shrink_0()
                    .border_r_1()
                    .border_color(p.line)
                    .text_size(px(13.4 * scale))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.bright)
                    .cursor_pointer()
                    .when(matches!(sel_area, Some((_, _, p0, p1)) if i >= p0 && i <= p1), |d| d.bg(p.sel_head).text_color(p.accent))
                    .hover(move |s| s.bg(p.hover))
                    .when(col_dragging == Some(col), |d| d.bg(p.tint).text_color(p.accent).cursor(CursorStyle::ClosedHand))
                    // 按住表头左右拖动排序（松手时若没拖动则照常弹出列菜单）
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                            let pos = (ev.position.x.as_f32(), ev.position.y.as_f32());
                            this.col_drag = Some(ColDrag { tab: tab_id, col, start_x: pos.0, target: 0, active: false, cur: pos });
                            // 立即重绘：拖动的全局鼠标监听在下一帧注册
                            cx.notify();
                        }),
                    )
                    .on_click(cx.listener(move |this, ev: &ClickEvent, w, cx| {
                        let just_dragged = this.col_drag.is_some_and(|d| d.active)
                            || this.col_drag_end.is_some_and(|t| t.elapsed() < std::time::Duration::from_millis(400));
                        if just_dragged {
                            return;
                        }
                        let pos = ev.position();
                        this.reset_count_inputs(cx);
                        this.toggle_popup(Popup::Head(col), pos.x.as_f32() - 24.0, pos.y.as_f32() + 8.0, false, w, cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .w_full()
                            .h_full()
                            .px(px(12.))
                            .child(div().child(icon_colored(icon_name, 14., p.muted)))
                            .child(div().flex_1().min_w_0().truncate().child(label))
                            .child(if sorted {
                                div().child(icon_colored(if sort_desc { "arrow-down" } else { "arrow-up" }, 15., p.accent))
                            } else {
                                div().child(icon_colored("chevron-down", 14., p.muted))
                            }),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("resize-{col}")))
                            .absolute()
                            .top_0()
                            .bottom_0()
                            .right(px(-3.))
                            .w(px(7.))
                            .cursor(CursorStyle::ResizeColumn)
                            .hover(move |s| s.bg(p.accent))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                    cx.stop_propagation();
                                    let start_w = this
                                        .active_tab()
                                        .map(|t| t.doc.base_width(col))
                                        .unwrap_or(150.0);
                                    this.col_resize = Some(ColResize {
                                        col,
                                        start_x: ev.position.x.as_f32(),
                                        start_w,
                                    });
                                    cx.notify();
                                }),
                            ),
                    ),
            );
        }

        // ---- 虚拟滚动行 ----
        let processor = cx.processor(move |this, range: std::ops::Range<usize>, _window, cx| {
            let Some(tab) = this.active_tab() else {
                return Vec::new();
            };
            let p = cx.theme().palette;
            range
                .map(|ix| {
                    let raw = tab.doc.order.get(ix).unwrap_or(0);
                    let row = tab.doc.row(raw);
                    let mut line = div()
                        .id(ix)
                        .flex()
                        .h(px(row_h))
                        .w(px(row_w.max(10.0)))
                        .border_b_1()
                        .border_color(p.line)
                        .hover(move |s| s.bg(mix(p.bg, p.hover, 0.58)))
                        .cursor(CursorStyle::Arrow);
                    for (i, col) in cols.iter().enumerate() {
                        let col = *col;
                        let w = widths[i];
                        let is_sel = selected == Some((ix, col));
                        let in_range = matches!(sel_area, Some((r0, r1, p0, p1)) if ix >= r0 && ix <= r1 && i >= p0 && i <= p1);
                        let is_editing = matches!(&editing, Some((r, c, _)) if *r == raw && *c == col);
                        let raw_text = row.get(col).map(String::as_str).unwrap_or("");
                        let raw_id = tab.doc.row_id(raw).unwrap_or(0) as usize;
                        let is_dirty = dirty_cells.contains(&(raw_id, col));
                        let cell = if is_editing {
                            let input = editing.as_ref().unwrap().2.clone();
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .w(px(w))
                                .h_full()
                                .flex_shrink_0()
                                .px(px(12.))
                                .overflow_hidden()
                                .border_r_1()
                                .border_color(p.line)
                                .bg(p.tint)
                                .shadow(vec![gpui::BoxShadow::new(px(0.), px(0.), p.accent).inset()])
                                .child(input)
                        } else {
                            let display = data::cell_preview(raw_text, 160);
                            let size = 14.0 * scale;
                            let tag = is_demo && col == 2;
                            let status = is_demo && col == 5;
                            let color = if is_dirty { p.gold } else { p.text };
                            let mut cell = div()
                                .relative()
                                .flex()
                                .items_center()
                                .w(px(w))
                                .h_full()
                                .flex_shrink_0()
                                .px(px(15.))
                                .overflow_hidden()
                                .border_r_1()
                                .border_color(p.line)
                                .text_size(px(size))
                                .text_color(color)
                                .cursor(if edit_mode { CursorStyle::IBeam } else { CursorStyle::Arrow })
                                .when(is_dirty, |d| d.bg(mix(p.bg, p.gold, 0.14)))
                                .when(in_range && !is_sel, |d| d.bg(p.sel).text_color(if is_dirty { p.gold } else { p.bright }))
                                .when(is_sel, |d| {
                                    d.bg(mix(p.bg, p.tint, 0.7))
                                        .text_color(p.bright)
                                        .shadow(vec![gpui::BoxShadow::new(px(0.), px(0.), p.accent).inset().spread_radius(px(1.5))])
                                });
                            let mut content = div().flex().items_center().gap(px(9.)).min_w_0();
                            if tag {
                                content = content.child(
                                    div()
                                        .px(px(9.))
                                        .rounded(px(5.))
                                        .bg(mix(p.bg, channel_color(&display, &p), 0.14))
                                        .text_color(channel_color(&display, &p))
                                        .font_weight(FontWeight::MEDIUM)
                                        .child(display.clone()),
                                );
                            } else if status {
                                content = content
                                    .child(
                                        div()
                                            .w(px(7.))
                                            .h(px(7.))
                                            .rounded(px(4.))
                                            .flex_none()
                                            .bg(status_color(&display, &p)),
                                    )
                                    .child(display.clone());
                            } else {
                                content = content.child(div().truncate().child(display.clone()));
                            }
                            if data::is_multiline(raw_text) {
                                let lines = data::line_count(raw_text);
                                content = content.child(
                                    div()
                                        .flex_none()
                                        .px(px(5.))
                                        .rounded(px(4.))
                                        .bg(mix(p.bg, p.accent, 0.16))
                                        .text_size(px(10.5))
                                        .text_color(p.accent)
                                        .child(tf!("{lines} 行", "{lines} lines")),
                                );
                            }
                            cell = cell.child(content);
                            if is_sel {
                                cell = cell.child(
                                    div()
                                        .absolute()
                                        .right(px(0.))
                                        .bottom(px(0.))
                                        .w(px(5.))
                                        .h(px(5.))
                                        .bg(p.accent),
                                );
                            }
                            // 多选区域外框（2px，类似 Excel）
                            if let Some((r0, r1, p0, p1)) = sel_area.filter(|_| in_range) {
                                let edge = || div().absolute().bg(p.sel_edge);
                                if ix == r0 {
                                    cell = cell.child(edge().top_0().left_0().right_0().h(px(2.)));
                                }
                                if ix == r1 {
                                    cell = cell.child(edge().bottom(px(-1.)).left_0().right_0().h(px(2.)));
                                }
                                if i == p0 {
                                    cell = cell.child(edge().left_0().top_0().bottom(px(-1.)).w(px(2.)));
                                }
                                if i == p1 {
                                    cell = cell.child(edge().right(px(-1.)).top_0().bottom(px(-1.)).w(px(2.)));
                                }
                            }
                            cell
                        };
                        let cell = cell
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    let on_editor = this
                                        .editing
                                        .as_ref()
                                        .is_some_and(|e| e.tab_id == tab_id && e.raw_row == raw && e.col == col);
                                    if on_editor {
                                        return;
                                    }
                                    if ev.click_count >= 2 {
                                        this.drag_sel = None;
                                        if edit_mode {
                                            if this.editing.is_some() {
                                                this.commit_edit(w, cx);
                                            }
                                            this.begin_edit(raw, col, w, cx);
                                        }
                                    } else if ev.modifiers.shift {
                                        if this.editing.is_some() {
                                            this.commit_edit(w, cx);
                                        }
                                        this.extend_to(ix, col, cx);
                                        this.focus_root(w, cx);
                                    } else {
                                        this.select_cell(ix, col, w, cx);
                                        this.drag_sel = Some(DragSel::Cells);
                                    }
                                }),
                            )
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                                    cx.stop_propagation();
                                    this.open_cell_menu(ix, col, ev.position.x.as_f32(), ev.position.y.as_f32(), w, cx);
                                }),
                            );
                        line = line.child(cell);
                    }
                    line
                })
                .collect()
        });

        let list = uniform_list(SharedString::from(format!("rows-{tab_id}")), n_rows, processor)
            .track_scroll(&scroll_handle)
            .with_horizontal_sizing_behavior(ListHorizontalSizingBehavior::Unconstrained)
            .flex_1()
            .min_h_0();

        div()
            .relative()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .bg(p.bg)
            .child(
                div()
                    .relative()
                    .h(px(GRID_HEAD_H))
                    .flex_none()
                    .overflow_hidden()
                    .bg(p.head)
                    .border_b_1()
                    .border_color(p.line)
                    .child(header_cells)
                    .child(
                        div()
                            .absolute()
                            .top_0()
                            .left_0()
                            .w(px(num_w))
                            .h_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .bg(p.head)
                            .border_r_1()
                            .border_color(p.line)
                            .text_color(p.muted)
                            .child(icon_colored("hash", 14., p.muted)),
                    ),
            )
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .relative()
                            .flex()
                            .flex_1()
                            .min_h_0()
                            .pl(px(num_w))
                            .child(list)
                            .child(self.render_row_numbers(&p, row_h, cx)),
                    )
                    // 拖动行号时横跨整行的插入指示线
                    .when_some(row_drop_y, |d, y| {
                        d.child(div().absolute().left_0().right(px(SB_W)).top(px(y - 1.5)).h(px(3.)).rounded(px(2.)).bg(p.accent))
                    })
                    .child(self.render_scrollbars(&p, cx)),
            )
            .when_some(col_drop_x, |d, x| {
                d.child(div().absolute().top_0().bottom_0().left(px(x - 1.5)).w(px(3.)).rounded(px(2.)).bg(p.accent))
            })
            .when(n_rows == 0 && is_filtered, |d| {
                d.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(p.muted)
                        .child(t("没有匹配的数据", "No matching rows")),
                )
            })
            .into_any_element()
    }

    /// 固定在左侧的行号列：随滚动偏移每帧重算可见范围。
    /// 左键点击选中该行有数据的列；按住拖动可上下排序；Shift+点击选中多行；右键弹出行菜单。
    fn render_row_numbers(&self, p: &Palette, row_h: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let p = *p;
        let offset = tab.scroll.0.borrow().base_handle.offset();
        let vh = tab.viewport.get().map(|b| b.size.height.as_f32()).unwrap_or(0.0);
        let n = tab.doc.order.len();
        let oy = offset.y.as_f32();
        let selected_row = tab.selected.map(|(r, _)| r);
        let vis = tab.doc.visible_cols();
        let rows_in = sel_rect(tab, &vis).map(|(r0, r1, _, _)| (r0, r1));
        let num_w = self.num_w();
        let text_size = 12.7 * self.scale();
        let tab_id = tab.id;
        // 鼠标事件的 y 是窗口坐标，换算成相对行号列顶部的偏移
        let top = tab.viewport.get().map(|b| b.origin.y.as_f32()).unwrap_or(0.0);
        // 内容坐标 = 视口内 y - 滚动偏移（oy ≤ 0）。用 f64：几千万行时 oy 达 1e9，f32 只能精确到 64~128px
        let row_at = move |y: f32| -> Option<usize> {
            let i = (((y - top) as f64 - oy as f64) / row_h as f64).floor();
            (i >= 0.0).then_some(i as usize).filter(|&i| i < n)
        };
        let dragging = self.row_drag.filter(|rd| rd.active && rd.tab == tab_id);
        // 整列由一个元素自绘：逐行绝对定位的子元素在 GPUI 里会丢边框，导致行号与表格错位
        let col = div()
            .id("row-numbers")
            .absolute()
            .top_0()
            .left(px(offset.x.as_f32()))
            .w(px(num_w))
            .h(px(vh.max(0.0)))
            .overflow_hidden()
            .cursor(if dragging.is_some() { CursorStyle::ClosedHand } else { CursorStyle::PointingHand })
            .child(RowNumbers { p, oy, row_h, vh, n, selected_row, rows_in, text_size, drag_from: dragging.map(|d| d.from) })
            // 左键：点击选中该行有数据的列；按住上下拖动则排序；Shift+点击 / 拖动选中多行
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    let y = ev.position.y.as_f32();
                    let Some(ix) = row_at(y) else {
                        return;
                    };
                    if this.editing.is_some() {
                        this.commit_edit(w, cx);
                    }
                    if ev.modifiers.shift {
                        this.select_rows(ix, true, cx);
                    } else {
                        this.select_rows(ix, false, cx);
                        this.row_drag = Some(RowDrag { tab: tab_id, from: ix, start_y: y, target: ix, active: false, cur: (ev.position.x.as_f32(), y) });
                        cx.notify();
                    }
                    this.focus_root(w, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &MouseDownEvent, w, cx| {
                    cx.stop_propagation();
                    let Some(ix) = row_at(ev.position.y.as_f32()) else {
                        return;
                    };
                    this.open_row_menu(ix, ev.position.x.as_f32(), ev.position.y.as_f32(), w, cx);
                }),
            );
        col.into_any_element()
    }

    fn render_scrollbars(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (_ox, _oy, vw, vh, max_x, max_y) = self.scroll_metrics();
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let base = tab.scroll.0.borrow().base_handle.clone();
        let offset = base.offset();
        let mut root = div().absolute().inset_0();
        if max_y > 0.5 && vh > 0.0 {
            let thumb_h = (vh * vh / (vh + max_y)).clamp(SB_MIN_THUMB, vh);
            let ratio = (-offset.y.as_f32() / max_y).clamp(0.0, 1.0);
            let top = ratio * (vh - thumb_h);
            let active = matches!(self.sb_drag, Some(d) if !d.horizontal);
            root = root.child(
                div()
                    .absolute()
                    .left(px(vw - SB_W))
                    .top(px(0.0))
                    .w(px(SB_W))
                    .h(px(vh))
                    .bg(mix(p.bg, p.border, 0.35))
                    .child(
                        div()
                            .id("sb-v")
                            .absolute()
                            .left(px(2.0))
                            .right(px(2.0))
                            .top(px(top))
                            .h(px(thumb_h))
                            .rounded(px(4.))
                            .bg(if active { p.accent } else { mix(p.bg, p.border, 0.9) })
                            .hover(move |s| s.bg(p.accent))
                            .cursor(CursorStyle::Arrow)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.start_sb_drag(false, ev, vh, thumb_h, cx);
                                }),
                            ),
                    ),
            );
        }
        if max_x > 0.5 && vw > 0.0 {
            let thumb_w = (vw * vw / (vw + max_x)).clamp(SB_MIN_THUMB, vw);
            let ratio = (-offset.x.as_f32() / max_x).clamp(0.0, 1.0);
            let left = ratio * (vw - thumb_w);
            let active = matches!(self.sb_drag, Some(d) if d.horizontal);
            let right_gap = if max_y > 0.5 { SB_W } else { 0.0 };
            let track_w = (vw - right_gap).max(0.0);
            root = root.child(
                div()
                    .absolute()
                    .left(px(0.0))
                    .top(px(vh - SB_W))
                    .w(px(track_w))
                    .h(px(SB_W))
                    .bg(mix(p.bg, p.border, 0.35))
                    .child(
                        div()
                            .id("sb-h")
                            .absolute()
                            .top(px(2.0))
                            .bottom(px(2.0))
                            .left(px(left))
                            .w(px(thumb_w))
                            .rounded(px(4.))
                            .bg(if active { p.accent } else { mix(p.bg, p.border, 0.9) })
                            .hover(move |s| s.bg(p.accent))
                            .cursor(CursorStyle::Arrow)
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |this, ev: &MouseDownEvent, _w, cx| {
                                    cx.stop_propagation();
                                    this.start_sb_drag(true, ev, vw, thumb_w, cx);
                                }),
                            ),
                    ),
            );
        }
        root.into_any_element()
    }

    /// 底部详情预览：完整显示选中单元格的内容（保留换行、自动换行、可滚动、可复制）。
    /// 编辑模式下变为多行编辑器；顶部边缘可拖拽调整高度。
    fn render_detail_panel(&self, p: &Palette, detail_h: f32, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(tab) = self.active_tab() else {
            return div().into_any_element();
        };
        let Some((disp_row, col)) = tab.selected else {
            return div().into_any_element();
        };
        let full = tab.doc.cell(disp_row, col).to_string();
        let addr = format!("{}{}", document::address(col), disp_row + 1);
        let label = tab.doc.label(col);
        const MAX_PREVIEW: usize = 6000;
        const HEAD_H: f32 = 34.0;

        // 面板编辑器（仅当它正对应当前选中单元格）
        let editor = self.panel.as_ref().filter(|pe| {
            pe.tab_id == tab.id && tab.doc.order.get(disp_row) == Some(pe.raw_row) && pe.col == col
        });
        let (edit_text, dirty, focused) = match editor {
            Some(pe) => {
                let t = pe.input.read(cx);
                (Some(t.text().to_string()), t.text() != pe.base, t.focus_handle.is_focused(window))
            }
            None => (None, false, false),
        };
        let shown_text = edit_text.as_deref().unwrap_or(&full);
        let chars = shown_text.chars().count();
        let lines = data::line_count(shown_text);
        let mut meta = format!("{addr} · {label}");
        if lines > 1 {
            meta.push_str(&tf!(" · {lines} 行", " · {lines} lines"));
        }
        meta.push_str(&tf!(" · {chars} 字符", " · {chars} chars"));
        let copy_text = edit_text.clone().unwrap_or_else(|| full.clone());

        let small_btn = |id: &'static str, label: String| {
            text_button(p, id.into(), label.into()).px(px(10.)).py(px(3.)).text_size(px(12.5))
        };
        let mut actions = div().ml_auto().flex().items_center().gap(px(4.)).flex_none();
        if editor.is_some() {
            actions = actions
                .child(disabled(
                    small_btn("detail-revert", t("还原", "Revert").into()).on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| {
                        this.revert_panel(cx);
                        if let Some(pe) = &this.panel {
                            let h = pe.input.read(cx).focus_handle.clone();
                            w.focus(&h, cx);
                        }
                    })),
                    !dirty,
                ))
                .child(disabled(
                    div()
                        .id("detail-apply")
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .bg(p.primary_bg)
                        .text_color(p.primary_text)
                        .cursor_pointer()
                        .hover(move |s| s.bg(p.primary_hover))
                        .child(t("应用", "Apply"))
                        .child(div().text_size(px(11.)).opacity(0.7).child(format!("{MOD} Enter")))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| {
                            this.commit_panel(cx);
                            this.focus_root(w, cx);
                            cx.notify();
                        })),
                    !dirty,
                ));
        }
        actions = actions
            .child(
                small_btn("detail-copy", if self.detail_copied { t("已复制 ✓", "Copied ✓").into() } else { t("复制", "Copy").into() })
                    .on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy_text.clone()));
                        this.detail_copied = true;
                        cx.notify();
                    })),
            )
            .child(
                small_btn("detail-close", t("关闭 ✕", "Close ✕").into()).on_click(cx.listener(|this, _ev: &ClickEvent, w, cx| {
                    this.commit_panel(cx);
                    this.detail_copied = false;
                    if let Some(tab) = this.active_tab_mut() {
                        tab.selected = None;
                        tab.anchor = None;
                    }
                    this.focus_root(w, cx);
                    cx.notify();
                })),
            );

        let header = div()
            .flex()
            .items_center()
            .h(px(HEAD_H))
            .flex_none()
            .px(px(14.))
            .gap(px(8.))
            .border_b_1()
            .border_color(p.line)
            .child(icon_colored(if editor.is_some() { "pencil" } else { "eye" }, 14., p.accent))
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(if editor.is_some() { p.accent } else { p.muted })
                    .child(if editor.is_some() { t("编辑", "Edit") } else { t("预览", "Preview") }),
            )
            .child(div().min_w_0().text_size(px(12.5)).text_color(p.muted).truncate().child(meta))
            .when(dirty, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .rounded(px(4.))
                        .bg(mix(p.bg, p.gold, 0.18))
                        .text_size(px(11.))
                        .text_color(p.gold)
                        .child(t("未应用", "Not applied")),
                )
            })
            .when(editor.is_some() && focused, |d| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(p.muted)
                        .child(tf!("Enter 换行 · {MOD} Enter 应用 · Esc 还原", "Enter new line · {MOD} Enter apply · Esc revert")),
                )
            })
            .child(actions);

        let body_h = (detail_h - HEAD_H - 1.0).max(40.0);
        let body = if let Some(pe) = editor {
            div()
                .id("detail-editor")
                .h(px(body_h))
                .flex_none()
                .flex()
                .px(px(16.))
                .py(px(10.))
                .bg(if focused { mix(p.chrome, p.bg, 0.6) } else { p.chrome })
                .child(div().size_full().flex().child(pe.input.clone()))
                .into_any_element()
        } else {
            let (shown, truncated) = data::detail_text(&full, MAX_PREVIEW);
            div()
                .id("detail-scroll")
                .h(px(body_h))
                .flex_none()
                .overflow_y_scroll()
                .px(px(16.))
                .py(px(10.))
                .text_size(px(13.5))
                .text_color(p.bright)
                .whitespace_normal()
                .child(div().child(shown))
                .when(truncated, |d| {
                    d.child(
                        div()
                            .mt(px(8.))
                            .text_size(px(12.))
                            .text_color(p.muted)
                            .child(if self.edit_mode {
                                tf!("… 内容超过 {} KB，仅预览前 {MAX_PREVIEW} 个字符，不支持在面板中编辑", "… Larger than {} KB: showing the first {MAX_PREVIEW} characters; editing in the panel is not supported", PANEL_EDIT_MAX / 1024)
                            } else {
                                tf!("… 内容较长，仅预览前 {MAX_PREVIEW} 个字符，点「复制」可获取完整内容", "… Long content: showing the first {MAX_PREVIEW} characters. Click Copy to get the full text")
                            }),
                    )
                })
                .into_any_element()
        };

        let dragging = self.detail_drag.is_some();
        // 顶部拖拽手柄：上下拖动调整面板高度，双击恢复默认
        let grip = div()
            .id("detail-grip")
            .absolute()
            .top(px(-4.))
            .left_0()
            .right_0()
            .h(px(8.))
            .occlude()
            .cursor(CursorStyle::ResizeUpDown)
            .flex()
            .justify_center()
            .items_center()
            .child(
                div()
                    .w_full()
                    .h(px(2.))
                    .bg(if dragging { p.accent } else { gpui::transparent_black() }),
            )
            .hover(move |s| s.bg(p.accent.opacity(0.18)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &MouseDownEvent, _w, cx| {
                    cx.stop_propagation();
                    if ev.click_count >= 2 {
                        this.detail_h = DETAIL_H;
                        this.detail_drag = None;
                    } else {
                        this.detail_drag = Some((ev.position.y.as_f32(), this.detail_h));
                    }
                    cx.notify();
                }),
            );

        div()
            .relative()
            .flex()
            .flex_col()
            .h(px(detail_h))
            .flex_none()
            .bg(p.chrome)
            .border_t_1()
            .border_color(if dragging { p.accent } else { p.line })
            .child(header)
            .child(body)
            .child(grip)
            .into_any_element()
    }

    fn render_footer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut left = div().flex().items_center().gap(px(13.));
        let mut right = div().flex().items_center().gap(px(4.));
        if let Some(tab) = self.active_tab() {
            let doc = &tab.doc;
            let total = doc.total_rows();
            let shown = doc.order.len();
            let rows_label = if shown != total {
                tf!("{} / {} 行", "{} / {} rows", fmt_num(shown), fmt_num(total))
            } else {
                tf!("{} 行", "{} rows", fmt_num(total))
            };
            let dirty_label = if doc.is_dirty() { t(" · 未保存", " · Unsaved") } else { "" };
            let save_msg = match (&doc.save_err, doc.save_ms) {
                (Some(e), _) => tf!("保存失败：{e}", "Save failed: {e}"),
                (None, Some(ms)) => tf!("已保存 · {ms} ms", "Saved · {ms} ms"),
                _ => String::new(),
            };
            left = left
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(p.accent)
                        .cursor_pointer()
                        .id("footer-info")
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                            this.open_dialog(Dialog::Info, cx);
                        }))
                        .child(icon_colored("zap", 15., p.accent))
                        .child(match tab.loading {
                            Some((done, total)) => {
                                let pct = if total > 0 { (done as f64 / total as f64 * 100.0).min(99.0) as u32 } else { 0 };
                                tf!("加载中 {pct}%", "Loading {pct}%")
                            }
                            None => tf!("打开 {} ms", "Opened in {} ms", doc.data.parse_ms),
                        }),
                )
                .when_some(tab.loading, |d, (done, total)| {
                    let ratio = if total > 0 { (done as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                    d.child(
                        div()
                            .w(px(90.))
                            .h(px(4.))
                            .rounded(px(2.))
                            .bg(p.border)
                            .overflow_hidden()
                            .child(div().h_full().w(px(90.0 * ratio)).bg(p.accent)),
                    )
                })
                .child(sep(p))
                .child(div().child(format!("{rows_label}{dirty_label}")))
                .child(div().child(tf!("{} 列", "{} columns", doc.n_cols())))
                .child(sep(p))
                .child(div().child(format!("{:.2} MB", doc.data.file_len as f64 / 1048576.0)))
                .child(sep(p))
                .child(div().child(doc.data.encoding))
                .child(sep(p))
                .child(div().text_color(if doc.save_err.is_some() { p.gold } else { p.muted }).child(save_msg));

            // 单格：地址；多选：区域地址 + 规模 + 统计（类似 Excel 状态栏）
            let vis = doc.visible_cols();
            let (addr, stats) = match sel_rect(tab, &vis) {
                Some((r0, r1, p0, p1)) if r1 > r0 || p1 > p0 => {
                    let a = format!(
                        "{}{}:{}{}",
                        document::address(vis[p0]),
                        r0 + 1,
                        document::address(vis[p1]),
                        r1 + 1
                    );
                    let size = tf!("{} 行 × {} 列", "{} rows × {} cols", fmt_num(r1 - r0 + 1), p1 - p0 + 1);
                    let st = match &self.sel_stats {
                        Some((_, Some(st))) => {
                            let mut s = tf!("计数 {}", "Count {}", fmt_num(st.filled));
                            if st.numeric > 0 {
                                s.push_str(&tf!(" · 求和 {} · 平均 {}", " · Sum {} · Average {}",
                                    fmt_f64(st.sum),
                                    fmt_f64(st.sum / st.numeric as f64)
                                ));
                                if st.numeric > 1 {
                                    s.push_str(&tf!(" · 最小 {} · 最大 {}", " · Min {} · Max {}", fmt_f64(st.min), fmt_f64(st.max)));
                                }
                            }
                            s
                        }
                        Some((_, None)) => t("统计中…", "Calculating…").to_string(),
                        None => String::new(),
                    };
                    (tf!("{a}（{size}）", "{a} ({size})"), st)
                }
                _ => match tab.selected {
                    Some((r, c)) => (format!("{}{}", document::address(c), r + 1), String::new()),
                    None => (String::new(), String::new()),
                },
            };
            right = right
                .when_some(self.toast.clone(), |d, t| {
                    d.child(div().text_color(p.accent).child(t)).child(sep(p))
                })
                .when(!stats.is_empty(), |d| d.child(div().text_color(p.muted).child(stats)).child(sep(p)))
                .child(div().text_color(p.bright).child(addr))
                .child(sep(p))
                .child(
                    disabled(icon_only_button(p, "zoom-out", "minus", 14.), self.zoom <= ZOOMS[0])
                        .px(px(6.))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                            if let Some(i) = ZOOMS.iter().position(|z| *z == this.zoom) {
                                if i > 0 {
                                    this.zoom = ZOOMS[i - 1];
                                    cx.notify();
                                }
                            }
                        })),
                )
                .child(
                    text_button(p, "zoom-label".into(), format!("{}%", self.zoom).into())
                        .px(px(6.))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                            this.zoom = 100;
                            cx.notify();
                        })),
                )
                .child(
                    disabled(icon_only_button(p, "zoom-in", "plus", 14.), self.zoom >= ZOOMS[ZOOMS.len() - 1])
                        .px(px(6.))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                            if let Some(i) = ZOOMS.iter().position(|z| *z == this.zoom) {
                                if i + 1 < ZOOMS.len() {
                                    this.zoom = ZOOMS[i + 1];
                                    cx.notify();
                                }
                            }
                        })),
                )
                .child(sep(p))
                .child(
                    icon_only_button(p, "footer-keys", "keyboard", 17.)
                        .px(px(6.))
                        .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                            this.open_dialog(Dialog::Shortcuts, cx);
                        })),
                );
        }
        div()
            .flex()
            .items_center()
            .h(px(FOOTER_H))
            .flex_none()
            .px(px(14.))
            .bg(p.chrome)
            .border_t_1()
            .border_color(p.line)
            .text_size(px(12.5))
            .text_color(p.muted)
            .child(left)
            .child(right.ml_auto())
    }

    fn open_dialog(&mut self, dialog: Dialog, cx: &mut Context<Self>) {
        self.popup = None;
        match &dialog {
            Dialog::Filter { col, text } => {
                let visible = self.active_tab().map(|t| t.doc.visible_cols()).unwrap_or_default();
                let col = if visible.contains(col) { *col } else { visible.first().copied().unwrap_or(0) };
                self.modal_col = Some(col);
                let input = self.modal_input.clone();
                let text = text.clone();
                input.update(cx, |i, cx| i.set_text(&text, cx));
                self.pending_modal_focus = true;
            }
            Dialog::Sort { col, .. } => {
                self.modal_col = Some(*col);
            }
            _ => {}
        }
        self.dialog = Some(dialog);
        cx.notify();
    }

    fn render_popup_layer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (x, y) = self.popup_pos;
        let popup = self.popup.clone().unwrap();
        let mut items = div().flex().flex_col();
        let mut width = POPUP_W;

        match popup {
            Popup::File => {
                items = items
                    .child(self.menu_item(p, t("打开文件…", "Open File…"), Some(format!("{MOD} O")), true, cx, |this, _w, cx| this.open_file_dialog(cx)))
                    .child(self.menu_item(p, t("保存", "Save"), Some(format!("{MOD} S")), self.active_tab().is_some(), cx, |this, w, cx| this.save_file(w, cx)))
                    .child(self.menu_item(p, t("另存为…", "Save As…"), Some(format!("Shift {MOD} S")), self.active_tab().is_some(), cx, |this, w, cx| this.save_as_dialog(w, cx)))
                    .child(self.menu_item(p, t("导出筛选结果…", "Export Filtered…"), None, self.active_tab().map(|t| t.doc.is_filtered()).unwrap_or(false), cx, |this, _w, cx| this.export_filtered(cx)))
                    .child(self.menu_item(p, t("文件信息", "File Info"), None, self.active_tab().is_some(), cx, |this, _w, cx| this.open_dialog(Dialog::Info, cx)));
            }
            Popup::Edit => {
                let can_undo = self.active_tab().map(|t| t.doc.can_undo()).unwrap_or(false);
                let can_redo = self.active_tab().map(|t| t.doc.can_redo()).unwrap_or(false);
                let edit_label = if self.edit_mode { t("切换只读", "Switch to Read-only") } else { t("启用编辑", "Enable Editing") };
                items = items
                    .child(self.menu_item(p, t("撤销", "Undo"), Some(format!("{MOD} Z")), can_undo, cx, |this, _w, cx| this.undo(cx)))
                    .child(self.menu_item(p, t("重做", "Redo"), Some(format!("Shift {MOD} Z")), can_redo, cx, |this, _w, cx| this.redo(cx)))
                    .child(self.menu_item(p, t("复制选区", "Copy Selection"), Some(format!("{MOD} C")), true, cx, |this, _w, cx| this.copy_selection(CopyKind::Plain, cx)))
                    .child(self.menu_item(p, t("粘贴", "Paste"), Some(format!("{MOD} V")), self.edit_mode, cx, |this, w, cx| this.paste(w, cx)))
                    .child(self.menu_item(p, t("全选", "Select All"), Some(format!("{MOD} A")), true, cx, |this, _w, cx| this.select_all(cx)))
                    .child(self.menu_item(p, t("搜索", "Search"), Some(format!("{MOD} F")), true, cx, |this, w, cx| {
                        let h = this.search_input.read(cx).focus_handle.clone();
                        w.focus(&h, cx);
                    }))
                    .child(self.menu_item(p, edit_label, None, true, cx, |this, w, cx| this.toggle_edit_mode(w, cx)));
            }
            Popup::View | Popup::Settings => {
                let light = cx.theme().light;
                let theme_label = if light { t("深色外观", "Dark Appearance") } else { t("浅色外观", "Light Appearance") };
                let row_label = if self.compact { t("标准行高", "Standard Row Height") } else { t("紧凑行高", "Compact Row Height") };
                items = items
                    .child(self.menu_item(p, theme_label, None, true, cx, |_this, _w, cx| toggle_theme(cx)))
                    .child(self.menu_item(p, row_label, None, true, cx, |this, _w, cx| {
                        this.compact = !this.compact;
                        cx.notify();
                    }))
                    .child(self.menu_item(p, t("恢复默认列宽", "Reset Column Widths"), None, true, cx, |this, _w, cx| {
                        if let Some(tab) = this.active_tab_mut() {
                            tab.doc.widths.clear();
                        }
                        cx.notify();
                    }))
                    .child(self.menu_item(p, t("重置缩放", "Reset Zoom"), None, true, cx, |this, _w, cx| {
                        this.zoom = 100;
                        cx.notify();
                    }))
                    .child(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(p.line))
                    .child(self.menu_item(p, t("Switch to English", "切换为中文"), None, true, cx, |this, _w, cx| {
                        this.toggle_language(cx)
                    }));
            }
            Popup::Help => {
                items = items
                    .child(self.menu_item(p, t("快捷键", "Keyboard Shortcuts"), None, true, cx, |this, _w, cx| this.open_dialog(Dialog::Shortcuts, cx)))
                    .child(self.menu_item(p, t("关于 RustCSV", "About RustCSV"), None, true, cx, |this, _w, cx| this.open_dialog(Dialog::About, cx)));
            }
            Popup::Columns => {
                width = 230.0;
                let tab = self.active_tab();
                let cols: Vec<usize> = tab.map(|t| t.doc.all_cols()).unwrap_or_default();
                let visible_count = tab.map(|t| t.doc.visible_cols().len()).unwrap_or(0);
                let labels: Vec<String> = cols.iter().map(|c| tab.map(|t| t.doc.label(*c)).unwrap_or_default()).collect();
                let mut list = div().id("cols-list").flex().flex_col().max_h(px(360.)).overflow_y_scroll();
                list = list.child(self.menu_item(p, t("显示全部列", "Show All Columns"), None, tab.map(|t| !t.doc.hidden.is_empty()).unwrap_or(false), cx, |this, _w, cx| {
                    if let Some(tab) = this.active_tab_mut() {
                        tab.doc.hidden.clear();
                    }
                    cx.notify();
                }));
                for (ix, &col) in cols.iter().enumerate() {
                    let label = &labels[ix];
                    let is_hidden = tab.map(|t| t.doc.is_col_hidden(col)).unwrap_or(false);
                    let off = !is_hidden && visible_count <= 1;
                    let mut item = btn_base(p, false)
                        .id(SharedString::from(format!("col-{col}")))
                        .w_full()
                        .justify_start()
                        .text_size(px(14.))
                        .child(
                            div()
                                .w(px(16.))
                                .text_color(p.accent)
                                .opacity(if is_hidden { 0.0 } else { 1.0 })
                                .child(icon_colored("check", 15., p.accent)),
                        )
                        .child(div().truncate().child(label.clone()));
                    if off {
                        item = item.opacity(0.36);
                    } else {
                        item = item.on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                            if let Some(tab) = this.active_tab_mut() {
                                if tab.doc.is_col_hidden(col) {
                                    tab.doc.hidden.remove(&(col as u32));
                                } else if tab.doc.visible_cols().len() > 1 {
                                    tab.doc.hide_col(col);
                                    if let Some((r, c)) = tab.selected {
                                        if c == col {
                                            tab.selected = Some((r, tab.doc.visible_cols()[0]));
                                        }
                                    }
                                }
                            }
                            cx.notify();
                        }));
                    }
                    list = list.child(item);
                }
                items = items.child(list);
            }
            Popup::Tabs => {
                width = 300.0;
                let n_all = self.tabs.len();
                // 序号与 Ctrl+1…8 / Ctrl+9（最后一个）对应
                let tab_no = |ix: usize, n: usize| -> String {
                    if ix < 8 {
                        format!("{}. ", ix + 1)
                    } else if ix + 1 == n {
                        "9. ".to_string()
                    } else {
                        String::new()
                    }
                };
                let mut list = div().id("tabs-list").flex().flex_col().max_h(px(420.)).overflow_y_scroll();
                for (ix, tab) in self.tabs.iter().enumerate() {
                    let id = tab.id;
                    let chosen = id == self.active;
                    let dirty = tab.doc.is_dirty();
                    let name = tab.doc.data.name.clone();
                    let sub = if tab.loading.is_some() {
                        t("加载中…", "Loading…").to_string()
                    } else {
                        tf!("{} 行", "{} rows", fmt_num(tab.doc.data.n_rows()))
                    };
                    list = list.child(
                        btn_base(p, chosen)
                            .id(SharedString::from(format!("tabs-item-{id}")))
                            .w_full()
                            .justify_start()
                            .gap(px(8.))
                            .font_weight(FontWeight::NORMAL)
                            .child(
                                div()
                                    .w(px(16.))
                                    .flex_none()
                                    .opacity(if chosen { 1.0 } else { 0.0 })
                                    .child(icon_colored("check", 15., p.accent)),
                            )
                            .child(icon_colored("file", 15., if chosen { p.accent } else { p.muted }))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(if chosen { p.bright } else { p.text })
                                    .child(format!("{}{name}{}", tab_no(ix, n_all), if dirty { " *" } else { "" })),
                            )
                            .child(div().flex_none().text_size(px(11.)).text_color(p.muted).child(sub))
                            .on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| {
                                cx.stop_propagation();
                                this.popup = None;
                                this.switch_tab(id, w, cx);
                            })),
                    );
                }
                items = items.child(list);
            }
            Popup::Cell => {
                width = 230.0;
                let tab = self.active_tab();
                let vis = tab.map(|t| t.doc.visible_cols()).unwrap_or_default();
                let rect = tab.and_then(|t| sel_rect(t, &vis));
                let cur = tab.and_then(|t| t.selected);
                let col = cur.map(|(_, c)| c).unwrap_or(0);
                let multi = matches!(rect, Some((r0, r1, p0, p1)) if r1 > r0 || p1 > p0);
                let value = match (tab, cur) {
                    (Some(t), Some((r, c))) => t.doc.cell(r, c),
                    _ => String::new(),
                };
                let short: String = {
                    let one = value.replace(['\r', '\n'], " ");
                    let mut s: String = one.chars().take(10).collect();
                    if one.chars().count() > 10 {
                        s.push('…');
                    }
                    s
                };
                let label = tab.map(|t| t.doc.label(col)).unwrap_or_default();
                let filtered = tab.map(|t| t.doc.is_filtered()).unwrap_or(false);
                let can_hide = vis.len() > 1;
                let em = self.edit_mode;
                let divider = || div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(p.line);
                let copy_label = if multi { t("复制选区", "Copy Selection") } else { t("复制", "Copy") };
                items = items
                    .child(self.menu_item(p, copy_label, Some(format!("{MOD} C")), rect.is_some(), cx, |this, _w, cx| {
                        this.copy_selection(CopyKind::Plain, cx)
                    }))
                    .child(self.menu_item(p, t("复制（含表头）", "Copy with Headers"), Some(format!("Shift {MOD} C")), rect.is_some(), cx, |this, _w, cx| {
                        this.copy_selection(CopyKind::WithHeader, cx)
                    }))
                    .child(self.menu_item(p, t("复制为 Markdown 表格", "Copy as Markdown Table"), None, rect.is_some(), cx, |this, _w, cx| {
                        this.copy_selection(CopyKind::Markdown, cx)
                    }))
                    .child(self.menu_item(p, t("粘贴", "Paste"), Some(format!("{MOD} V")), em, cx, |this, w, cx| this.paste(w, cx)))
                    .child(self.menu_item(p, t("清空内容", "Clear Contents"), Some("Delete".into()), em, cx, |this, w, cx| {
                        this.clear_selection_cells(w, cx)
                    }))
                    .child(divider())
                    .child(self.menu_item(
                        p,
                        &if short.trim().is_empty() { t("按此值筛选", "Filter by This Value").to_string() } else { tf!("筛选「{label}」包含「{short}」", "Filter \"{label}\" containing \"{short}\"") },
                        None,
                        !value.trim().is_empty() && !multi,
                        cx,
                        move |this, _w, cx| {
                            if let Some(tab) = this.active_tab_mut() {
                                tab.doc.filter_col = Some(col);
                                tab.doc.filter_text = value.clone();
                                tab.anchor = None;
                            }
                            this.recompute(cx);
                        },
                    ))
                    .when(filtered, |d| {
                        d.child(self.menu_item(p, t("清除筛选与搜索", "Clear Filter & Search"), None, true, cx, |this, _w, cx| {
                            if let Some(tab) = this.active_tab_mut() {
                                tab.doc.filter_col = None;
                                tab.doc.filter_text.clear();
                                tab.doc.query.clear();
                            }
                            let input = this.search_input.clone();
                            input.update(cx, |i, cx| i.set_text("", cx));
                            this.recompute(cx);
                        }))
                    })
                    .child(self.menu_item(p, &tf!("按「{label}」升序", "Sort \"{label}\" Ascending"), None, true, cx, move |this, _w, cx| this.apply_sort(col, false, cx)))
                    .child(self.menu_item(p, &tf!("按「{label}」降序", "Sort \"{label}\" Descending"), None, true, cx, move |this, _w, cx| this.apply_sort(col, true, cx)))
                    .child(divider())
                    .child(self.menu_item(p, t("选中整行", "Select Entire Row"), None, cur.is_some(), cx, |this, _w, cx| {
                        let (r0, r1) = this
                            .active_tab()
                            .and_then(|t| sel_rect(t, &t.doc.visible_cols()))
                            .map(|(r0, r1, _, _)| (r0, r1))
                            .unwrap_or((0, 0));
                        this.select_rows(r0, false, cx);
                        if r1 > r0 {
                            this.select_rows(r1, true, cx);
                        }
                    }))
                    .child(self.menu_item(p, t("选中整列", "Select Entire Column"), None, cur.is_some(), cx, move |this, _w, cx| this.select_column(col, cx)))
                    .child(self.menu_item(p, t("全选", "Select All"), Some(format!("{MOD} A")), true, cx, |this, _w, cx| this.select_all(cx)))
                    .child(self.menu_item(p, t("隐藏此列", "Hide Column"), None, can_hide, cx, move |this, _w, cx| {
                        if let Some(tab) = this.active_tab_mut() {
                            if tab.doc.visible_cols().len() > 1 {
                                tab.doc.hide_col(col);
                                tab.anchor = None;
                                if let Some((r, c)) = tab.selected {
                                    if c == col {
                                        tab.selected = Some((r, tab.doc.visible_cols()[0]));
                                    }
                                }
                            }
                        }
                        cx.notify();
                    }));
            }
            Popup::Head(col) => {
                width = 280.0;
                let tab = self.active_tab();
                let sorted = tab.map(|t| t.doc.sort_col == Some(col)).unwrap_or(false);
                let can_hide = tab.map(|t| t.doc.visible_cols().len() > 1).unwrap_or(false);
                let editable = tab.map(|t| !t.saving && t.loading.is_none()).unwrap_or(false);
                items = items
                    .child(self.menu_item(p, t("升序排列", "Sort Ascending"), None, true, cx, move |this, _w, cx| this.apply_sort(col, false, cx)))
                    .child(self.menu_item(p, t("降序排列", "Sort Descending"), None, true, cx, move |this, _w, cx| this.apply_sort(col, true, cx)))
                    .child(self.menu_item(p, t("取消排序", "Clear Sort"), None, sorted, cx, |this, _w, cx| {
                        if let Some(tab) = this.active_tab_mut() {
                            tab.doc.sort_col = None;
                        }
                        this.recompute(cx);
                    }))
                    .child(self.menu_item(p, t("筛选此列", "Filter This Column"), None, true, cx, move |this, _w, cx| {
                        let text = this.active_tab().map(|t| t.doc.filter_text.clone()).unwrap_or_default();
                        this.open_dialog(Dialog::Filter { col, text }, cx);
                    }))
                    .child(self.menu_item(p, t("选中整列", "Select Entire Column"), None, true, cx, move |this, _w, cx| this.select_column(col, cx)))
                    .child(self.menu_item(p, t("隐藏此列", "Hide Column"), None, can_hide, cx, move |this, _w, cx| {
                        if let Some(tab) = this.active_tab_mut() {
                            if tab.doc.visible_cols().len() > 1 {
                                tab.doc.hide_col(col);
                                if let Some((r, c)) = tab.selected {
                                    if c == col {
                                        tab.selected = Some((r, tab.doc.visible_cols()[0]));
                                    }
                                }
                            }
                        }
                        cx.notify();
                    }))
                    .child(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(p.line))
                    .child(self.count_item(p, "col-insert-left", t("在左侧插入", "Insert Left"), t("列", "cols"), 0, editable, cx, move |this, n, cx| {
                        this.insert_col_relative(col, true, n, cx)
                    }))
                    .child(self.count_item(p, "col-insert-right", t("在右侧插入", "Insert Right"), t("列", "cols"), 1, editable, cx, move |this, n, cx| {
                        this.insert_col_relative(col, false, n, cx)
                    }))
                    .child(self.menu_item(p, t("删除此列", "Delete Column"), None, editable && can_hide, cx, move |this, _w, cx| {
                        this.delete_col_at(col, cx)
                    }));
            }
            Popup::Row(row) => {
                width = 280.0;
                let tab = self.active_tab();
                let vis = tab.map(|t| t.doc.visible_cols()).unwrap_or_default();
                let rect = tab.and_then(|t| sel_rect(t, &vis));
                let (r0, r1) = match rect {
                    Some((r0, r1, _, _)) if row >= r0 && row <= r1 => (r0, r1),
                    _ => (row, row),
                };
                let count = r1 - r0 + 1;
                let editable = tab.map(|t| !t.saving && t.loading.is_none()).unwrap_or(false);
                let hidden_rows = tab.map(|t| t.doc.hidden_rows.len()).unwrap_or(0);
                let divider = || div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(p.line);
                items = items
                    .child(self.count_item(p, "row-insert-above", t("在上方插入", "Insert Above"), t("行", "rows"), 0, editable, cx, |this, n, cx| {
                        this.insert_rows_relative(true, n, cx)
                    }))
                    .child(self.count_item(p, "row-insert-below", t("在下方插入", "Insert Below"), t("行", "rows"), 1, editable, cx, |this, n, cx| {
                        this.insert_rows_relative(false, n, cx)
                    }))
                    .child(divider())
                    .child(self.menu_item(
                        p,
                        &if count > 1 { tf!("删除选中的 {count} 行", "Delete {count} Selected Rows") } else { t("删除该行", "Delete Row").to_string() },
                        None,
                        editable,
                        cx,
                        move |this, _w, cx| this.delete_selected_rows(cx),
                    ))
                    .child(self.menu_item(
                        p,
                        &if count > 1 { tf!("隐藏选中的 {count} 行", "Hide {count} Selected Rows") } else { t("隐藏该行", "Hide Row").to_string() },
                        None,
                        true,
                        cx,
                        move |this, _w, cx| this.hide_selected_rows(cx),
                    ));
                if hidden_rows > 0 {
                    items = items.child(self.menu_item(
                        p,
                        &tf!("显示隐藏的 {hidden_rows} 行", "Show {hidden_rows} Hidden Row(s)"),
                        None,
                        true,
                        cx,
                        |this, _w, cx| this.unhide_all_rows(cx),
                    ));
                }
            }
        }

        div()
            .absolute()
            .inset_0()
            .child(
                div()
                    .id("popup-backdrop")
                    .absolute()
                    .inset_0()
                    .occlude()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(|this, _ev: &MouseDownEvent, _w, cx| {
                            cx.stop_propagation();
                            this.popup = None;
                            cx.notify();
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _ev: &MouseDownEvent, _w, cx| {
                            cx.stop_propagation();
                            this.popup = None;
                            cx.notify();
                        }),
                    ),
            )
            .child(
                div()
                    .id("popup-card")
                    .absolute()
                    .left(px(x))
                    .top(px(y))
                    .w(px(width))
                    .flex()
                    .flex_col()
                    .p(px(6.))
                    .rounded(px(10.))
                    .bg(p.chrome)
                    .border_1()
                    .border_color(p.border)
                    .shadow(vec![gpui::BoxShadow::new(px(0.), px(12.), p.shadow).blur_radius(px(36.))])
                    .text_color(p.text)
                    .text_size(px(14.))
                    .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
                    .child(items),
            )
    }

    /// 带数量输入框的菜单项（插入 N 行 / N 列）。点数量框只聚焦输入；点文字或在框里按 Enter 执行。
    #[allow(clippy::too_many_arguments)]
    fn count_item(
        &self,
        p: &Palette,
        id: &'static str,
        label: &str,
        unit: &str,
        k: usize,
        enabled: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, usize, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let p = *p;
        let input = self.row_count_inputs[k].clone();
        let count_box = div()
            .id(SharedString::from(format!("{id}-count")))
            .flex()
            .items_center()
            .gap(px(6.))
            // 阻止冒泡到整行按钮，避免点输入框就触发插入
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .on_click(|_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .w(px(52.))
                    .h(px(28.))
                    .px(px(8.))
                    .flex()
                    .items_center()
                    .rounded(px(5.))
                    .bg(p.bg)
                    .border_1()
                    .border_color(p.border)
                    .cursor(CursorStyle::IBeam)
                    .child(input),
            )
            .child(div().text_size(px(13.)).text_color(p.text).child(unit.to_string()));
        let mut d = btn_base(&p, false)
            .id(id)
            .w_full()
            .justify_between()
            .font_weight(FontWeight::NORMAL)
            .child(div().child(label.to_string()))
            .child(count_box);
        if enabled {
            d = d.on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                cx.stop_propagation();
                this.popup = None;
                let n = this.row_count(k, cx);
                f(this, n, cx);
                this.pending_focus = true;
                cx.notify();
            }));
        } else {
            d = d.opacity(0.36).cursor(CursorStyle::Arrow);
        }
        d
    }

    fn reset_count_inputs(&mut self, cx: &mut Context<Self>) {
        for input in self.row_count_inputs.clone() {
            input.update(cx, |i, cx| i.set_text("1", cx));
        }
    }

    fn menu_item(
        &self,
        p: &Palette,
        label: &str,
        hint: Option<String>,
        enabled: bool,
        cx: &mut Context<Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl IntoElement {
        let label = label.to_string();
        let mut item = btn_base(p, false)
            .id(SharedString::from(format!("mi-{label}")))
            .w_full()
            .justify_between()
            .font_weight(FontWeight::NORMAL)
            .when(!enabled, |d| d.opacity(0.36).cursor(CursorStyle::Arrow));
        if enabled {
            item = item.on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| {
                cx.stop_propagation();
                this.popup = None;
                f(this, w, cx);
                cx.notify();
            }));
        }
        item.child(div().truncate().child(label)).when_some(hint, |d, h| {
            d.child(div().text_size(px(11.)).text_color(p.muted).child(h))
        })
    }

    /// 在指定列的左侧或右侧插入一列（结构修改，可撤销）。
    fn insert_col_relative(&mut self, col: usize, left: bool, n: usize, cx: &mut Context<Self>) {
        self.commit_panel(cx);
        self.editing = None;
        let Some(tab) = self.active_tab() else {
            return;
        };
        let Some(pos) = tab.doc.data.col_pos(col as u32) else {
            return;
        };
        let at = if left { pos } else { pos + 1 };
        {
            let tab = self.active_tab_mut().unwrap();
            // 新列名「新列 k」：跳过表里已有的名字（保存后编号会重新开始，不能只按新增次数编号）
            let used: std::collections::HashSet<String> = tab.doc.all_cols().iter().map(|c| tab.doc.label(*c)).collect();
            let mut k = 0usize;
            let headers = (0..n)
                .map(|_| loop {
                    k += 1;
                    let name = tf!("新列 {}", "New Column {}", k);
                    if !used.contains(&name) {
                        break name;
                    }
                })
                .collect();
            tab.doc.insert_cols(at, headers);
            tab.doc.save_ms = None;
        }
        self.toast(tf!("已插入 {n} 列", "Inserted {n} column(s)"), cx);
        cx.notify();
    }

    /// 删除列（结构修改，可撤销）。
    fn delete_col_at(&mut self, col: usize, cx: &mut Context<Self>) {
        self.commit_panel(cx);
        self.editing = None;
        let Some(tab) = self.active_tab_mut() else {
            return;
        };
        let Some(was_pos) = tab.doc.data.col_pos(col as u32) else {
            return;
        };
        if !tab.doc.delete_col(col) {
            return;
        }
        tab.doc.save_ms = None;
        // 选区若落在被删列（或已被隐藏的列）上，改选到原位置上的列
        let vis = tab.doc.visible_cols();
        if let Some((r, c)) = tab.selected {
            if c == col || !vis.contains(&c) {
                if let Some(&c0) = vis.get(was_pos.min(vis.len().saturating_sub(1))) {
                    tab.selected = Some((r, c0));
                } else {
                    tab.selected = None;
                }
                tab.anchor = None;
            }
        }
        self.panel = None;
        self.toast(t("已删除 1 列", "Deleted 1 column"), cx);
        self.recompute(cx);
        cx.notify();
    }

    fn apply_sort(&mut self, col: usize, desc: bool, cx: &mut Context<Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.doc.sort_col = Some(col);
            tab.doc.sort_desc = desc;
        }
        self.recompute(cx);
    }

    fn render_dialog(&self, p: &Palette, dialog: &Dialog, cx: &mut Context<Self>) -> impl IntoElement {
        let mut card = div()
            .flex()
            .flex_col()
            .w(px(420.))
            .max_w(px(560.))
            .p(px(22.))
            .rounded(px(10.))
            .bg(p.chrome)
            .border_1()
            .border_color(p.border)
            .shadow(vec![gpui::BoxShadow::new(px(0.), px(12.), p.shadow).blur_radius(px(36.))])
            .text_color(p.text)
            .text_size(px(14.))
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation());

        let title = match dialog {
            Dialog::Shortcuts => t("快捷键", "Keyboard Shortcuts"),
            Dialog::Info => t("文件信息", "File Info"),
            Dialog::About => t("关于 RustCSV", "About RustCSV"),
            Dialog::Filter { .. } => t("筛选", "Filter"),
            Dialog::Sort { .. } => t("排序", "Sort"),
            Dialog::ConfirmClose { .. } => t("未保存的修改", "Unsaved Changes"),
        };
        let head = div()
            .flex()
            .items_center()
            .justify_between()
            .mb(px(18.))
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.bright)
                    .child(title),
            )
            .child(
                btn_base(p, false)
                    .id("dialog-x")
                    .p(px(4.))
                    .child(icon_colored("x", 16., p.text))
                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                        this.dialog = None;
                        cx.notify();
                    })),
            );
        card = card.child(head);

        match dialog {
            Dialog::Shortcuts => {
                let shortcuts: [(&str, &str); 19] = [
                    (t("打开文件", "Open File"), "O"),
                    (t("保存", "Save"), "S"),
                    (t("另存为", "Save As"), "Shift + S"),
                    (t("搜索", "Search"), "F"),
                    (t("编辑模式", "Edit Mode"), "E"),
                    (t("撤销", "Undo"), "Z"),
                    (t("重做", "Redo"), "Shift + Z"),
                    (t("复制选区", "Copy Selection"), "C"),
                    (t("复制（含表头）", "Copy with Headers"), "Shift + C"),
                    (t("粘贴到选区", "Paste into selection"), "V"),
                    (t("全选", "Select All"), "A"),
                    (t("多选：拖动 / Shift+点击 / Shift+方向键", "Multi-select: drag / Shift+click / Shift+arrows"), "Shift"),
                    (t("清空选区内容", "Clear selection"), "Delete"),
                    (t("移动选中", "Move selection"), t("方向键", "Arrow keys")),
                    (t("编辑选中单元格", "Edit selected cell"), "Enter"),
                    (t("选中整行", "Select row"), t("单击行号", "Click row number")),
                    (t("调整行顺序", "Reorder rows"), t("拖动行号", "Drag row number")),
                    (t("调整列顺序", "Reorder columns"), t("拖动列标题", "Drag column header")),
                    (t("关闭弹层 / 取消选中", "Close popup / deselect"), "Esc"),
                ];
                for (name, key) in shortcuts {
                    let key_label = if key == "Shift" {
                        t("右键查看更多", "Right-click for more").to_string()
                    } else if key.contains("Shift") {
                        key.replace("Shift", &format!("{MOD} + Shift"))
                    } else if key.len() <= 2 && key.is_ascii() {
                        format!("{MOD} + {key}")
                    } else {
                        key.to_string()
                    };
                    card = card.child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .mb(px(10.))
                            .child(name)
                            .child(
                                div()
                                    .px(px(6.))
                                    .py(px(2.))
                                    .rounded(px(4.))
                                    .border_1()
                                    .border_color(p.border)
                                    .bg(p.head)
                                    .text_size(px(11.))
                                    .text_color(p.muted)
                                    .child(key_label),
                            ),
                    );
                }
            }
            Dialog::Info => {
                if let Some(tab) = self.active_tab() {
                    let d = &tab.doc;
                    let lines = [
                        d.data.name.clone(),
                        tf!("{} · {} 行 × {} 列", "{} · {} rows × {} columns",
                            if d.data.path.is_some() { t("本地文件", "Local file") } else { t("示例数据", "Sample data") },
                            fmt_num(d.total_rows()),
                            d.n_cols()
                        ),
                        tf!("打开耗时（含读取或示例生成）{} ms", "Open time {} ms", d.data.parse_ms),
                        tf!("分隔符：{}　编码：{}", "Delimiter: {}   Encoding: {}",
                            match d.data.delimiter {
                                '\t' => t("制表符", "Tab").to_string(),
                                c => c.to_string(),
                            },
                            d.data.encoding
                        ),
                        tf!("文件大小：{:.2} MB", "File size: {:.2} MB", d.data.file_len as f64 / 1048576.0),
                        if d.data.is_mapped() {
                            tf!("常驻内存：{:.1} MB（内存映射，单元格按需从磁盘读取）", "Resident memory: {:.1} MB (memory-mapped, cells are read from disk on demand)",
                                d.data.resident_bytes() as f64 / 1048576.0
                            )
                        } else {
                            tf!("常驻内存：{:.1} MB（内存数据）", "Resident memory: {:.1} MB (in-memory data)", d.data.resident_bytes() as f64 / 1048576.0)
                        },
                    ];
                    for line in lines {
                        card = card.child(div().mb(px(10.)).child(line));
                    }
                }
            }
            Dialog::ConfirmClose { tab_id } => {
                let tab_id = *tab_id;
                let tab = self.tabs.iter().find(|t| t.id == tab_id);
                let name = tab.map(|t| t.doc.data.name.clone()).unwrap_or_default();
                let (edits, structural) = tab.map(|t| t.doc.change_summary()).unwrap_or((0, 0));
                let saving = tab.map(|t| t.saving).unwrap_or(false);
                let can_save = tab.map(|t| t.doc.data.path.is_some() && t.loading.is_none()).unwrap_or(false);
                card = card
                    .child(
                        div()
                            .mb(px(8.))
                            .text_color(p.bright)
                            .child(tf!("「{name}」有未保存的修改，关闭前要保存吗？", "\"{name}\" has unsaved changes. Save before closing?")),
                    )
                    .child(div().mb(px(20.)).text_size(px(12.5)).text_color(p.muted).child({
                        let what = if structural > 0 {
                            tf!("{edits} 处单元格修改、{structural} 步行列结构修改", "{edits} cell edit(s) and {structural} row/column change(s)")
                        } else {
                            tf!("{edits} 处单元格修改", "{edits} cell edit(s)")
                        };
                        if can_save {
                            tf!("共 {what}；不保存将丢失这些修改。", "Total: {what}. They will be lost if you don't save.")
                        } else {
                            tf!("共 {what}；示例数据无法保存，关闭将丢失这些修改。", "Total: {what}. Sample data can't be saved, so closing will discard them.")
                        }
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                text_button(p, "close-cancel".into(), t("取消", "Cancel").into()).on_click(cx.listener(
                                    |this, _ev: &ClickEvent, w, cx| {
                                        this.dialog = None;
                                        this.focus_root(w, cx);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(div().flex_1())
                            .child(
                                btn_base(p, false)
                                    .id("close-discard")
                                    .px(px(14.))
                                    .py(px(8.))
                                    .border_1()
                                    .border_color(p.border)
                                    .text_color(p.text)
                                    .child(t("不保存", "Don't Save"))
                                    .on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| {
                                        this.dialog = None;
                                        this.close_tab(tab_id, cx);
                                        this.focus_root(w, cx);
                                    })),
                            )
                            .child(disabled(
                                div()
                                    .id("close-save")
                                    .px(px(16.))
                                    .py(px(8.))
                                    .rounded(px(7.))
                                    .bg(p.primary_bg)
                                    .text_color(p.primary_text)
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(p.primary_hover))
                                    .child(if saving { t("保存中…", "Saving…") } else { t("保存并关闭", "Save & Close") })
                                    .on_click(cx.listener(move |this, _ev: &ClickEvent, w, cx| {
                                        if !can_save || saving {
                                            return;
                                        }
                                        this.dialog = None;
                                        if let Some(tab) = this.tab_mut(tab_id) {
                                            tab.close_after_save = true;
                                        }
                                        this.save_tab(tab_id, cx);
                                        this.focus_root(w, cx);
                                        cx.notify();
                                    })),
                                !can_save || saving,
                            )),
                    );
            }
            Dialog::About => {
                // 显示当前版本号，方便与「下载新版本」里的最新版对比
                let version = env!("CARGO_PKG_VERSION");
                for line in [
                    tf!("RustCSV {version} · 本地 CSV 大文件查看与编辑工具", "RustCSV {version} · A local viewer and editor for large CSV files"),
                    t("文件仅在本机处理，不会上传到任何服务器。", "Files are processed on this computer and never uploaded anywhere.").to_string(),
                    t("双击单元格编辑，拖动表头右缘调整列宽；保存会覆盖原文件并保留原编码与换行，不想覆盖可用「另存为」。", "Double-click a cell to edit; drag a header's right edge to resize. Saving overwrites the original file and keeps its encoding and line endings; use Save As to keep the original.").to_string(),
                    t("基于 Rust + GPUI 构建。", "Built with Rust + GPUI.").to_string(),
                ] {
                    card = card.child(div().mb(px(10.)).child(line));
                }
                // GitHub 链接：打开仓库 / 查看最新版本下载
                let link = |id: &'static str, icon: &'static str, label: String, url: &'static str| {
                    btn_base(p, false)
                        .id(id)
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .border_1()
                        .border_color(p.border)
                        .text_size(px(13.))
                        .text_color(p.accent)
                        .child(icon_colored(icon, 15., p.accent))
                        .child(label)
                        .on_click(cx.listener(move |_this, _ev: &ClickEvent, _w, cx| cx.open_url(url)))
                };
                card = card.child(
                    div()
                        .mt(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(link(
                            "about-github",
                            "external",
                            t("GitHub 仓库", "GitHub Repository").to_string(),
                            "https://github.com/TsingCode/RustCSV",
                        ))
                        .child(link(
                            "about-releases",
                            "download",
                            t("下载新版本", "Download Latest").to_string(),
                            "https://github.com/TsingCode/RustCSV/releases/latest",
                        )),
                );
            }
            Dialog::Filter { col, .. } => {
                let cols: Vec<usize> = self.active_tab().map(|t| t.doc.visible_cols()).unwrap_or_default();
                let chosen = self.modal_col.unwrap_or(*col);
                let labels: Vec<String> = cols
                    .iter()
                    .map(|c| self.active_tab().map(|t| t.doc.label(*c)).unwrap_or_default())
                    .collect();
                let mut chips = div().flex().flex_wrap().gap(px(6.)).mb(px(14.));
                for (i, c) in cols.iter().enumerate() {
                    let c = *c;
                    let is_chosen = c == chosen;
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("fcol-{c}")))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if is_chosen { p.accent } else { p.border })
                            .bg(if is_chosen { p.tint } else { p.bg })
                            .text_color(if is_chosen { p.accent } else { p.text })
                            .text_size(px(13.))
                            .cursor_pointer()
                            .child(labels[i].clone())
                            .on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                                this.modal_col = Some(c);
                                cx.notify();
                            })),
                    );
                }
                card = card
                    .child(div().text_size(px(12.5)).text_color(p.muted).mb(px(6.)).child(t("筛选列", "Filter column")))
                    .child(chips)
                    .child(
                        div()
                            .h(px(40.))
                            .px(px(10.))
                            .mb(px(16.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .bg(p.bg)
                            .border_1()
                            .border_color(p.border)
                            .child(self.modal_input.clone()),
                    );
                let col_for_apply = chosen;
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            text_button(p, "filter-clear".into(), t("清除筛选", "Clear Filter").into()).on_click(cx.listener(
                                |this, _ev: &ClickEvent, _w, cx| {
                                    if let Some(tab) = this.active_tab_mut() {
                                        tab.doc.filter_col = None;
                                        tab.doc.filter_text.clear();
                                    }
                                    this.dialog = None;
                                    this.recompute(cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .id("filter-apply")
                                .px(px(16.))
                                .py(px(8.))
                                .rounded(px(7.))
                                .bg(p.primary_bg)
                                .text_color(p.primary_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.primary_hover))
                                .child(t("应用筛选", "Apply Filter"))
                                .on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                                    let text = this.modal_input_text(cx);
                                    if let Some(tab) = this.active_tab_mut() {
                                        tab.doc.filter_col = Some(col_for_apply);
                                        tab.doc.filter_text = text;
                                    }
                                    this.dialog = None;
                                    this.recompute(cx);
                                })),
                        ),
                );
            }
            Dialog::Sort { col, desc } => {
                let cols: Vec<usize> = self.active_tab().map(|t| t.doc.visible_cols()).unwrap_or_default();
                let chosen = if cols.contains(col) { *col } else { self.modal_col.unwrap_or(*col) };
                let labels: Vec<String> = cols
                    .iter()
                    .map(|c| self.active_tab().map(|t| t.doc.label(*c)).unwrap_or_default())
                    .collect();
                let mut chips = div().flex().flex_wrap().gap(px(6.)).mb(px(14.));
                for (i, c) in cols.iter().enumerate() {
                    let c = *c;
                    let is_chosen = c == chosen;
                    chips = chips.child(
                        div()
                            .id(SharedString::from(format!("scol-{c}")))
                            .px(px(10.))
                            .py(px(4.))
                            .rounded(px(6.))
                            .border_1()
                            .border_color(if is_chosen { p.accent } else { p.border })
                            .bg(if is_chosen { p.tint } else { p.bg })
                            .text_color(if is_chosen { p.accent } else { p.text })
                            .text_size(px(13.))
                            .cursor_pointer()
                            .child(labels[i].clone())
                            .on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                                this.modal_col = Some(c);
                                cx.notify();
                            })),
                    );
                }
                card = card
                    .child(div().text_size(px(12.5)).text_color(p.muted).mb(px(6.)).child(t("排序列", "Sort column")))
                    .child(chips)
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .mb(px(16.))
                            .child(
                                div()
                                    .id("sort-asc")
                                    .flex_1()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if !*desc { p.accent } else { p.border })
                                    .bg(if !*desc { p.tint } else { p.bg })
                                    .text_color(if !*desc { p.accent } else { p.text })
                                    .cursor_pointer()
                                    .child(t("升序", "Ascending"))
                                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                                        if let Some(Dialog::Sort { desc, .. }) = &mut this.dialog {
                                            *desc = false;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .id("sort-desc")
                                    .flex_1()
                                    .px(px(10.))
                                    .py(px(8.))
                                    .rounded(px(6.))
                                    .border_1()
                                    .border_color(if *desc { p.accent } else { p.border })
                                    .bg(if *desc { p.tint } else { p.bg })
                                    .text_color(if *desc { p.accent } else { p.text })
                                    .cursor_pointer()
                                    .child(t("降序", "Descending"))
                                    .on_click(cx.listener(|this, _ev: &ClickEvent, _w, cx| {
                                        if let Some(Dialog::Sort { desc, .. }) = &mut this.dialog {
                                            *desc = true;
                                        }
                                        cx.notify();
                                    })),
                            ),
                    );
                let desc_for_apply = *desc;
                card = card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            text_button(p, "sort-clear".into(), t("清除排序", "Clear Sort").into()).on_click(cx.listener(
                                |this, _ev: &ClickEvent, _w, cx| {
                                    if let Some(tab) = this.active_tab_mut() {
                                        tab.doc.sort_col = None;
                                    }
                                    this.dialog = None;
                                    this.recompute(cx);
                                },
                            )),
                        )
                        .child(
                            div()
                                .id("sort-apply")
                                .px(px(16.))
                                .py(px(8.))
                                .rounded(px(7.))
                                .bg(p.primary_bg)
                                .text_color(p.primary_text)
                                .font_weight(FontWeight::SEMIBOLD)
                                .cursor_pointer()
                                .hover(move |s| s.bg(p.primary_hover))
                                .child(t("应用排序", "Apply Sort"))
                                .on_click(cx.listener(move |this, _ev: &ClickEvent, _w, cx| {
                                    this.dialog = None;
                                    this.apply_sort(chosen, desc_for_apply, cx);
                                })),
                        ),
                );
            }
        }

        div()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(p.overlay)
            .occlude()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, _w, cx| {
                    this.dialog = None;
                    cx.notify();
                }),
            )
            .child(card)
    }
}

// ============================================================
// 入口
// ============================================================

pub fn key_bindings() -> Vec<KeyBinding> {
    let m = if cfg!(target_os = "macos") { "cmd" } else { "ctrl" };
    let leak = |k: &str| -> &'static str { Box::leak(k.to_string().into_boxed_str()) };
    let mut keys = vec![
        KeyBinding::new(leak(&format!("{m}-o")), OpenFile, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-s")), SaveFile, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-shift-s")), SaveAs, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-f")), FocusSearch, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-e")), ToggleEditMode, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-z")), Undo, Some("RustCSV")),
        KeyBinding::new(leak(&format!("{m}-shift-z")), Redo, Some("RustCSV")),
    ];
    if cfg!(target_os = "macos") {
        keys.push(KeyBinding::new("cmd-q", Quit, None));
    }
    keys.extend(input::key_bindings());
    keys
}

/// macOS 顶部菜单栏（没有菜单时 ⌘Q 等系统快捷键不可用）。
fn set_mac_menus(cx: &mut App) {
    use gpui::{Menu, MenuItem};
    cx.set_menus(vec![
        Menu::new("RustCSV").items([
            MenuItem::action(t("Switch to English", "切换为中文"), ToggleLanguage),
            MenuItem::separator(),
            MenuItem::action(t("退出 RustCSV", "Quit RustCSV"), Quit),
        ]),
        Menu::new(t("文件", "File")).items([
            MenuItem::action(t("打开…", "Open…"), OpenFile),
            MenuItem::action(t("保存", "Save"), SaveFile),
            MenuItem::action(t("另存为…", "Save As…"), SaveAs),
        ]),
        Menu::new(t("编辑", "Edit")).items([
            MenuItem::action(t("撤销", "Undo"), Undo),
            MenuItem::action(t("重做", "Redo"), Redo),
            MenuItem::separator(),
            MenuItem::action(t("剪切", "Cut"), input::Cut),
            MenuItem::action(t("复制", "Copy"), input::Copy),
            MenuItem::action(t("粘贴", "Paste"), input::Paste),
            MenuItem::action(t("全选", "Select All"), input::SelectAll),
            MenuItem::separator(),
            MenuItem::action(t("搜索", "Search"), FocusSearch),
            MenuItem::action(t("切换编辑模式", "Toggle Edit Mode"), ToggleEditMode),
        ]),
    ]);
}

/// Finder「打开方式」/ 拖到 Dock 图标传来的 file:// URL → 本地路径。
fn path_from_url(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = rest.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(b);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let p = PathBuf::from(String::from_utf8(out).ok()?);
    p.exists().then_some(p)
}

pub fn run() {
    let mut paths: Vec<PathBuf> = Vec::new();
    let mut demo = false;
    for arg in std::env::args().skip(1) {
        if arg == "--demo" {
            demo = true;
        } else {
            let p = PathBuf::from(arg);
            if p.exists() {
                paths.push(p);
            }
        }
    }
    // 界面语言：环境变量 RUSTCSV_LANG（zh / en）> 上次的选择 > 系统语言（非中文系统默认英文）
    i18n::set_en(crate::settings::initial_lang_en());

    let app = gpui_platform::application();
    // macOS 双击 csv / 拖到 Dock 图标时，文件通过 open-urls 事件传入（而非命令行参数）
    let (url_tx, url_rx) = async_channel::unbounded::<Vec<String>>();
    app.on_open_urls(move |urls| {
        let _ = url_tx.send_blocking(urls);
    });
    app.run(move |cx: &mut App| {
        // 主题：RUSTCSV_LIGHT > 上次的选择 > 系统外观（首次启动跟随系统深色 / 浅色）
        let system_light = matches!(
            cx.window_appearance(),
            gpui::WindowAppearance::Light | gpui::WindowAppearance::VibrantLight
        );
        let mut theme = Theme::dark();
        if crate::settings::initial_theme_light(system_light) {
            theme.toggle();
        }
        cx.set_global(theme);
        cx.bind_keys(key_bindings());
        if cfg!(target_os = "macos") {
            cx.on_action(|_: &Quit, cx| cx.quit());
            set_mac_menus(cx);
            // 关闭最后一个窗口即退出（macOS 默认会让应用留在 Dock 里）
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
        }
        let handle = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds::from_corners(
                        point(px(100.), px(70.)),
                        point(px(1400.), px(900.)),
                    ))),
                    // 隐藏系统标题栏，由应用头部充当标题栏（避免出现两行 "RustCSV"）
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("RustCSV".into()),
                        appears_transparent: true,
                        traffic_light_position: Some(point(px(14.), px(18.))),
                    }),
                    window_min_size: Some(size(px(720.0), px(480.0))),
                    window_background: WindowBackgroundAppearance::Opaque,
                    ..WindowOptions::default()
                },
                move |_, cx| {
                    let paths = paths.clone();
                    cx.new(|cx| CsvViewer::new(paths, demo, cx))
                },
            )
            .unwrap();
        cx.spawn(async move |cx| {
            while let Ok(urls) = url_rx.recv().await {
                let paths: Vec<PathBuf> = urls.iter().filter_map(|u| path_from_url(u)).collect();
                let _ = handle.update(cx, |view, window, cx| {
                    for p in paths {
                        view.open_path(p, cx);
                    }
                    window.activate_window();
                });
            }
        })
        .detach();
        cx.activate(true);
    });
}
