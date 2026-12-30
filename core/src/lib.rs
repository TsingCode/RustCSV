//! CSV 数据模型。
//!
//! 磁盘文件不再整份载入内存：用 mmap 映射文件，只为每一行记录一个 4 字节的相对偏移
//! （按块存放，块内 u32 + 块基址 u64），单元格在显示 / 搜索 / 排序时才按需从映射区解析。
//! 一个 5GB、50 万行的文件常驻内存只有约 2MB 的行索引；文件页由操作系统按需换入换出。
//!
//! 编辑写入一个很小的覆盖层（edits），保存时未修改的字节直接从映射区整段拷贝，
//! 因而保留原编码 / 换行符，几十 GB 的文件也只需顺序写一遍。

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering as AtOrd};
use std::sync::Arc;

// ============================================================
// 界面语言
// ============================================================

/// 界面语言（简体中文 / English）。全局开关，界面与数据层共用。
pub mod i18n {
    use std::sync::atomic::{AtomicBool, Ordering};

    static EN: AtomicBool = AtomicBool::new(false);

    pub fn is_en() -> bool {
        EN.load(Ordering::Relaxed)
    }

    pub fn set_en(en: bool) {
        EN.store(en, Ordering::Relaxed);
    }

    /// 按当前语言二选一。
    pub fn t(zh: &'static str, en: &'static str) -> &'static str {
        if is_en() {
            en
        } else {
            zh
        }
    }
}

/// 双语 format!：\`tf!("{} 行", "{} rows", n)\`，两种语言的参数相同。
#[macro_export]
macro_rules! tf {
    ($zh:literal, $en:literal $(, $arg:expr)* $(,)?) => {
        if $crate::i18n::is_en() {
            format!($en $(, $arg)*)
        } else {
            format!($zh $(, $arg)*)
        }
    };
}

use i18n::t;

/// 单元格覆盖层：原始行号 → (列号 → 新值)。
pub type Edits = BTreeMap<u32, BTreeMap<u32, String>>;

// ============================================================
// 行索引
// ============================================================

/// 一块连续字节（约 64MB）内所有记录的起始偏移。
pub struct IndexChunk {
    /// 块在文件中的起止字节
    pub base: u64,
    pub end: u64,
    /// 每条记录相对 base 的起点；块不超过 4GB，u32 足够。Arc 便于保存后复用。
    pub rel: Arc<Vec<u32>>,
    /// 块内最多的字段数
    pub max_fields: usize,
}

impl IndexChunk {
    pub fn len(&self) -> usize {
        self.rel.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rel.is_empty()
    }

    /// 第 i 条记录的字节范围（含行尾换行，以及紧随其后的空行）。
    fn span(&self, i: usize) -> (usize, usize) {
        let s = self.base as usize + self.rel[i] as usize;
        let e = match self.rel.get(i + 1) {
            Some(r) => self.base as usize + *r as usize,
            None => self.end as usize,
        };
        (s, e)
    }
}

#[derive(Clone, Default)]
pub struct RowIndex {
    pub chunks: Vec<Arc<IndexChunk>>,
    /// starts[k]：第 k 块之前的总行数
    starts: Vec<usize>,
    total: usize,
}

impl RowIndex {
    pub fn push(&mut self, chunk: Arc<IndexChunk>) {
        if chunk.is_empty() {
            return;
        }
        self.starts.push(self.total);
        self.total += chunk.len();
        self.chunks.push(chunk);
    }

    pub fn len(&self) -> usize {
        self.total
    }

    pub fn is_empty(&self) -> bool {
        self.total == 0
    }

    fn locate(&self, row: usize) -> Option<(usize, usize)> {
        if row >= self.total {
            return None;
        }
        let k = self.starts.partition_point(|&s| s <= row) - 1;
        Some((k, row - self.starts[k]))
    }

    pub fn span(&self, row: usize) -> Option<(usize, usize)> {
        let (k, i) = self.locate(row)?;
        Some(self.chunks[k].span(i))
    }

    /// 每块对应的行号范围（用于并行扫描）。
    fn row_ranges(&self) -> Vec<(usize, usize)> {
        self.chunks.iter().zip(&self.starts).map(|(c, &s)| (s, s + c.len())).collect()
    }

    /// 索引本身占用的堆内存（字节）。
    pub fn heap_bytes(&self) -> usize {
        self.chunks.iter().map(|c| c.rel.capacity() * 4 + 64).sum::<usize>() + self.starts.capacity() * 8
    }
}

/// 把映射区某段移出本进程的工作集：页面回到系统文件缓存，内存紧张时可直接回收，
/// 再次访问时从缓存（或磁盘）换回。用于整表扫描（建索引 / 搜索 / 排序 / 保存）之后，
/// 避免扫过的几 GB 文件页都算在本进程头上。
pub fn release(map: &memmap2::Mmap, start: usize, end: usize) {
    let end = end.min(map.len());
    if start >= end {
        return;
    }
    #[cfg(windows)]
    unsafe {
        #[link(name = "kernel32")]
        extern "system" {
            fn VirtualUnlock(addr: *const core::ffi::c_void, size: usize) -> i32;
        }
        // 对未锁定的页调用 VirtualUnlock 会将其移出工作集（MSDN 记载的行为），返回值可忽略
        VirtualUnlock(map.as_ptr().add(start) as *const _, end - start);
    }
    #[cfg(unix)]
    unsafe {
        let _ = map.unchecked_advise_range(memmap2::UncheckedAdvice::DontNeed, start, end - start);
    }
}

/// 数据来源：磁盘文件走内存映射；内置示例数据直接放内存。
#[derive(Clone)]
pub enum Source {
    Mem(Arc<Vec<Vec<String>>>),
    Map { map: Arc<memmap2::Mmap>, index: RowIndex },
}

// ============================================================
// CsvData
// ============================================================

/// 结构布局：行 / 列的显示顺序与新增行列。None 表示与文件原始顺序一致（不占内存）。
/// 行 / 列都用稳定 id 标识：原始行列 id 即文件中的序号，新增行 id 从 orig_rows 起、
/// 新增列 id 从 n_cols 起；覆盖层（edits）也按 id 存放，所以删除 / 移动不会丢失修改。
#[derive(Clone, Default, PartialEq)]
pub struct Layout {
    /// 逻辑行号 → 行 id
    pub rows: Option<Arc<Vec<u32>>>,
    /// 逻辑列位置 → 列 id
    pub cols: Option<Arc<Vec<u32>>>,
    /// 新增列的列名（列 id = n_cols + 下标）
    pub added_headers: Vec<String>,
    pub added_rows: usize,
    pub added_cols: usize,
}

/// 一次结构修改（用于撤销 / 重做）。行列都按位置与稳定 id 记录。
#[derive(Clone, Debug)]
pub enum StructOp {
    /// 在位置 at 插入 n 个新行（行 id 为 first..first+n）
    InsertRows { at: usize, first: u32, n: usize },
    /// 删除位置 pos（升序）上的行，ids 为对应的行 id
    DeleteRows { pos: Vec<usize>, ids: Vec<u32> },
    /// 第 from 行移动到第 to 行
    MoveRow { from: usize, to: usize },
    /// 在列位置 at 插入 n 个新列（列 id 为 first..first+n）
    InsertCols { at: usize, first: u32, n: usize },
    DeleteCol { at: usize, id: u32 },
    /// 第 from 列移动到第 to 列（按全部列计，含隐藏列）
    MoveCol { from: usize, to: usize },
}

impl Layout {
    pub fn is_plain(&self) -> bool {
        self.rows.is_none() && self.cols.is_none() && self.added_headers.is_empty() && self.added_rows == 0 && self.added_cols == 0
    }
}

/// 一整个 CSV 表。Arc 共享给 UI 线程与后台任务；克隆只复制索引块的 Arc 与覆盖层。
#[derive(Clone)]
pub struct CsvData {
    pub path: Option<PathBuf>,
    pub name: String,
    pub headers: Vec<String>,
    pub source: Source,
    pub edits: Edits,
    pub file_len: u64,
    pub parse_ms: u128,
    pub delimiter: char,
    pub encoding: &'static str,
    /// 按列估算的像素宽度（后台线程算好，UI 不再阻塞）。
    pub col_widths: Vec<f32>,
    /// 文件原始列数
    pub n_cols: usize,
    pub layout: Layout,
}

impl CsvData {
    /// 内存数据（示例数据 / 测试）。
    pub fn from_rows(path: Option<PathBuf>, name: String, headers: Vec<String>, rows: Vec<Vec<String>>) -> Self {
        let max_cells = rows.iter().map(|r| r.len()).max().unwrap_or(0);
        let n_cols = headers.len().max(max_cells).max(1);
        let col_widths = measure_columns(&headers, &rows);
        let est = rows.iter().map(|r| r.iter().map(|c| c.len() as u64 + 1).sum::<u64>()).sum();
        Self {
            path,
            name,
            headers,
            source: Source::Mem(Arc::new(rows)),
            edits: Edits::new(),
            file_len: est,
            parse_ms: 0,
            delimiter: ',',
            encoding: "UTF-8",
            col_widths,
            n_cols,
            layout: Layout::default(),
        }
    }

    /// 打开失败时显示错误信息的占位表。
    pub fn message(name: &str, msg: String) -> Self {
        let mut d = Self::from_rows(None, name.to_string(), vec![msg], Vec::new());
        d.col_widths = vec![400.0];
        d
    }

    /// 文件本身的列数（不含新增列）。
    pub fn n_cols(&self) -> usize {
        match &self.layout.cols {
            Some(c) => c.len(),
            None => self.n_cols,
        }
    }

    /// 文件本身的行数（不含新增行）。
    pub fn source_rows(&self) -> usize {
        match &self.source {
            Source::Mem(rows) => rows.len(),
            Source::Map { index, .. } => index.len(),
        }
    }

    pub fn n_rows(&self) -> usize {
        match &self.layout.rows {
            Some(r) => r.len(),
            None => self.source_rows(),
        }
    }

    /// 逻辑行号 → 行 id（布局未改动时即行号本身）。
    pub fn row_id(&self, logical: usize) -> Option<u32> {
        match &self.layout.rows {
            Some(r) => r.get(logical).copied(),
            None => (logical < self.source_rows()).then_some(logical as u32),
        }
    }

    /// 逻辑列位置 → 列 id。
    pub fn col_id(&self, pos: usize) -> Option<u32> {
        match &self.layout.cols {
            Some(c) => c.get(pos).copied(),
            None => (pos < self.n_cols).then_some(pos as u32),
        }
    }

    /// 列 id → 逻辑位置。
    pub fn col_pos(&self, col: u32) -> Option<usize> {
        match &self.layout.cols {
            Some(c) => c.iter().position(|&x| x == col),
            None => ((col as usize) < self.n_cols).then_some(col as usize),
        }
    }

    /// 列名（按列 id）。
    pub fn header(&self, col: u32) -> String {
        match self.headers.get(col as usize) {
            Some(h) => h.clone(),
            None => self.layout.added_headers.get(col as usize - self.n_cols).cloned().unwrap_or_default(),
        }
    }

    pub fn is_mapped(&self) -> bool {
        matches!(self.source, Source::Map { .. })
    }

    /// 常驻内存估算：行索引 + 覆盖层 + 布局（映射的文件页不计入，由系统按需管理）。
    pub fn resident_bytes(&self) -> usize {
        let edits: usize = self.edits.values().flat_map(|m| m.values()).map(|v| v.len() + 48).sum();
        let layout = self.layout.rows.as_ref().map(|r| r.capacity() * 4).unwrap_or(0)
            + self.layout.cols.as_ref().map(|r| r.capacity() * 4).unwrap_or(0);
        match &self.source {
            Source::Mem(rows) => rows.iter().flatten().map(|c| c.len() + 24).sum::<usize>() + edits + layout,
            Source::Map { index, .. } => index.heap_bytes() + edits + layout,
        }
    }

    fn gb(&self) -> bool {
        self.encoding != "UTF-8"
    }

    /// 映射区中某行（行 id）的原始字节。
    pub fn row_bytes(&self, row: usize) -> Option<&[u8]> {
        match &self.source {
            Source::Map { map, index } => index.span(row).map(|(s, e)| &map[s..e]),
            Source::Mem(_) => None,
        }
    }

    /// 文件中的原始值（不含覆盖层），按列 id 索引；新增行返回空。
    pub fn base_row(&self, row: usize) -> Vec<String> {
        match &self.source {
            Source::Mem(rows) => rows.get(row).cloned().unwrap_or_default(),
            Source::Map { .. } => match self.row_bytes(row) {
                Some(b) => parse_row(b, self.delimiter as u8, self.gb()),
                None => Vec::new(),
            },
        }
    }

    /// 当前值（应用覆盖层），按行 id、列 id 索引。
    pub fn row(&self, row: usize) -> Vec<String> {
        let mut r = self.base_row(row);
        if let Some(e) = self.edits.get(&(row as u32)) {
            for (&c, v) in e {
                let c = c as usize;
                if r.len() <= c {
                    r.resize(c + 1, String::new());
                }
                r[c] = v.clone();
            }
        }
        r
    }

    /// 内存数据且无修改时借用，避免克隆。
    fn fields(&self, row: usize) -> Cow<'_, [String]> {
        if let Source::Mem(rows) = &self.source {
            if !self.edits.contains_key(&(row as u32)) {
                return Cow::Borrowed(rows.get(row).map(|r| r.as_slice()).unwrap_or(&[]));
            }
        }
        Cow::Owned(self.row(row))
    }

    /// 单元格当前值（行 id、列 id）。
    pub fn cell(&self, row: usize, col: usize) -> String {
        if let Some(v) = self.edits.get(&(row as u32)).and_then(|e| e.get(&(col as u32))) {
            return v.clone();
        }
        match &self.source {
            Source::Mem(rows) => rows.get(row).and_then(|r| r.get(col)).cloned().unwrap_or_default(),
            Source::Map { .. } => {
                if col >= self.n_cols {
                    return String::new();
                }
                let Some(b) = self.row_bytes(row) else {
                    return String::new();
                };
                if self.gb() {
                    parse_row(b, self.delimiter as u8, true).into_iter().nth(col).unwrap_or_default()
                } else {
                    nth_field(b, self.delimiter as u8, col).unwrap_or_default()
                }
            }
        }
    }

    /// 文件中的原值（不含覆盖层）。
    pub fn base_cell(&self, row: usize, col: usize) -> String {
        match &self.source {
            Source::Mem(rows) => rows.get(row).and_then(|r| r.get(col)).cloned().unwrap_or_default(),
            Source::Map { .. } => {
                if col >= self.n_cols {
                    return String::new();
                }
                let Some(b) = self.row_bytes(row) else {
                    return String::new();
                };
                if self.gb() {
                    parse_row(b, self.delimiter as u8, true).into_iter().nth(col).unwrap_or_default()
                } else {
                    nth_field(b, self.delimiter as u8, col).unwrap_or_default()
                }
            }
        }
    }

    /// 写入覆盖层；与文件原值相同则移除该项。
    pub fn set_edit(&mut self, row: usize, col: usize, value: String) {
        let base = self.base_cell(row, col);
        let key = row as u32;
        if value == base {
            if let Some(e) = self.edits.get_mut(&key) {
                e.remove(&(col as u32));
                if e.is_empty() {
                    self.edits.remove(&key);
                }
            }
        } else {
            self.edits.entry(key).or_default().insert(col as u32, value);
        }
    }

    // ---- 结构编辑：行 / 列 的插入、删除、移动（只改布局，不改映射数据） ----
    // 每个操作返回一个 StructOp，撤销 / 重做只记录操作本身（几十字节），不保存整份行顺序快照。

    /// 当前的行 id 顺序（可写副本）。
    pub fn rows_vec(&self) -> Vec<u32> {
        match &self.layout.rows {
            Some(r) => r.as_ref().clone(),
            None => (0..self.source_rows() as u32).collect(),
        }
    }

    /// 当前的列 id 顺序（可写副本）。
    pub fn cols_vec(&self) -> Vec<u32> {
        match &self.layout.cols {
            Some(c) => c.as_ref().clone(),
            None => (0..self.n_cols as u32).collect(),
        }
    }

    /// 可原地修改的行顺序（首次结构修改时才生成，每行 4 字节）。
    fn rows_mut(&mut self) -> &mut Vec<u32> {
        if self.layout.rows.is_none() {
            self.layout.rows = Some(Arc::new((0..self.source_rows() as u32).collect()));
        }
        Arc::make_mut(self.layout.rows.as_mut().unwrap())
    }

    fn cols_mut(&mut self) -> &mut Vec<u32> {
        if self.layout.cols.is_none() {
            self.layout.cols = Some(Arc::new((0..self.n_cols as u32).collect()));
        }
        Arc::make_mut(self.layout.cols.as_mut().unwrap())
    }

    /// 在逻辑位置 at 之前插入 n 个空行。
    pub fn insert_rows(&mut self, at: usize, n: usize) -> StructOp {
        let at = at.min(self.n_rows());
        let first = self.source_rows() as u32 + self.layout.added_rows as u32;
        self.layout.added_rows += n;
        let op = StructOp::InsertRows { at, first, n };
        self.apply_op(&op);
        op
    }

    /// 删除给定逻辑位置的行。
    pub fn delete_rows(&mut self, logical: &[usize]) -> StructOp {
        let n = self.n_rows();
        let mut pos: Vec<usize> = logical.iter().copied().filter(|&i| i < n).collect();
        pos.sort_unstable();
        pos.dedup();
        let ids = pos.iter().filter_map(|&i| self.row_id(i)).collect();
        let op = StructOp::DeleteRows { pos, ids };
        self.apply_op(&op);
        op
    }

    /// 把逻辑行 from 移动到最终位置 to（移动后它位于第 to 行）。
    pub fn move_row(&mut self, from: usize, to: usize) -> Option<StructOp> {
        let n = self.n_rows();
        if from >= n {
            return None;
        }
        let to = to.min(n - 1);
        if to == from {
            return None;
        }
        let op = StructOp::MoveRow { from, to };
        self.apply_op(&op);
        Some(op)
    }

    /// 在逻辑列位置 at 之前插入多列（headers 为新列名）。
    pub fn insert_cols(&mut self, at: usize, headers: Vec<String>) -> StructOp {
        let at = at.min(self.n_cols());
        let first = self.n_cols as u32 + self.layout.added_cols as u32;
        let n = headers.len();
        self.layout.added_headers.extend(headers);
        self.layout.added_cols += n;
        let op = StructOp::InsertCols { at, first, n };
        self.apply_op(&op);
        op
    }

    /// 在逻辑列位置 at 之前插入一列。
    pub fn insert_col(&mut self, at: usize, header: String) -> StructOp {
        self.insert_cols(at, vec![header])
    }

    /// 把第 from 列移动到最终位置 to（按全部列计）。
    pub fn move_col(&mut self, from: usize, to: usize) -> Option<StructOp> {
        let n = self.n_cols();
        if from >= n {
            return None;
        }
        let to = to.min(n - 1);
        if to == from {
            return None;
        }
        let op = StructOp::MoveCol { from, to };
        self.apply_op(&op);
        Some(op)
    }

    /// 删除逻辑列位置 at 的列（至少保留一列）。
    pub fn delete_col(&mut self, at: usize) -> Option<StructOp> {
        if at >= self.n_cols() || self.n_cols() <= 1 {
            return None;
        }
        let id = self.col_id(at)?;
        let op = StructOp::DeleteCol { at, id };
        self.apply_op(&op);
        Some(op)
    }

    /// 执行（重做）一个结构操作。
    pub fn apply_op(&mut self, op: &StructOp) {
        match op {
            StructOp::InsertRows { at, first, n } => {
                let v = self.rows_mut();
                let at = (*at).min(v.len());
                v.splice(at..at, *first..*first + *n as u32);
            }
            StructOp::DeleteRows { pos, .. } => {
                let v = self.rows_mut();
                // 从后往前删，前面的位置不受影响；连续区间一次 drain
                let mut i = pos.len();
                while i > 0 {
                    let end = pos[i - 1];
                    let mut start = end;
                    i -= 1;
                    while i > 0 && pos[i - 1] + 1 == start {
                        start = pos[i - 1];
                        i -= 1;
                    }
                    if end < v.len() {
                        v.drain(start..=end);
                    }
                }
            }
            StructOp::MoveRow { from, to } => {
                let v = self.rows_mut();
                if *from < v.len() {
                    let id = v.remove(*from);
                    let at = (*to).min(v.len());
                    v.insert(at, id);
                }
            }
            StructOp::InsertCols { at, first, n } => {
                let v = self.cols_mut();
                let at = (*at).min(v.len());
                v.splice(at..at, *first..*first + *n as u32);
            }
            StructOp::DeleteCol { at, .. } => {
                let v = self.cols_mut();
                if *at < v.len() {
                    v.remove(*at);
                }
            }
            StructOp::MoveCol { from, to } => {
                let v = self.cols_mut();
                if *from < v.len() {
                    let id = v.remove(*from);
                    let at = (*to).min(v.len());
                    v.insert(at, id);
                }
            }
        }
    }

    /// 撤销一个结构操作。
    pub fn revert_op(&mut self, op: &StructOp) {
        match op {
            StructOp::InsertRows { at, n, .. } => {
                let v = self.rows_mut();
                let end = (at + n).min(v.len());
                v.drain(*at..end);
            }
            StructOp::DeleteRows { pos, ids } => {
                let v = self.rows_mut();
                // 按原位置从小到大插回，即可还原（连续区间一次 splice）
                let mut i = 0;
                while i < pos.len() {
                    let start = pos[i];
                    let mut j = i + 1;
                    while j < pos.len() && pos[j] == pos[j - 1] + 1 {
                        j += 1;
                    }
                    let at = start.min(v.len());
                    v.splice(at..at, ids[i..j].iter().copied());
                    i = j;
                }
            }
            StructOp::MoveRow { from, to } => {
                let v = self.rows_mut();
                if *to < v.len() {
                    let id = v.remove(*to);
                    let at = (*from).min(v.len());
                    v.insert(at, id);
                }
            }
            StructOp::InsertCols { at, n, .. } => {
                let v = self.cols_mut();
                let end = (at + n).min(v.len());
                v.drain(*at..end);
            }
            StructOp::DeleteCol { at, id } => {
                let v = self.cols_mut();
                let at = (*at).min(v.len());
                v.insert(at, *id);
            }
            StructOp::MoveCol { from, to } => {
                let v = self.cols_mut();
                if *to < v.len() {
                    let id = v.remove(*to);
                    let at = (*from).min(v.len());
                    v.insert(at, id);
                }
            }
        }
    }

    /// 行 / 列顺序是否与文件不同（新增行列只有出现在顺序里才算）。
    pub fn is_structural(&self) -> bool {
        self.layout.rows.is_some() || self.layout.cols.is_some()
    }

    /// 结构修改全部撤销后，顺序表虽然还在但与文件一致：可以走普通保存（只重写改过的行）。
    fn effectively_plain(&self) -> bool {
        let src = self.source_rows();
        let rows_ok = self.layout.rows.as_ref().is_none_or(|r| r.len() == src && r.iter().enumerate().all(|(i, &id)| id as usize == i));
        let cols_ok = self.layout.cols.as_ref().is_none_or(|c| c.len() == self.n_cols && c.iter().enumerate().all(|(i, &id)| id as usize == i));
        rows_ok
            && cols_ok
            && self
                .edits
                .iter()
                .all(|(r, m)| (*r as usize) < src && m.keys().all(|c| (*c as usize) < self.n_cols))
    }

    /// 流式加载：追加一块行索引。
    pub fn push_chunk(&mut self, chunk: Arc<IndexChunk>, n_cols: usize) {
        if let Source::Map { index, .. } = &mut self.source {
            index.push(chunk);
        }
        self.n_cols = self.n_cols.max(n_cols);
    }

    /// 第 k 块扫描完后释放其文件页（仅当行顺序未改动时有效）。
    fn release_chunk(&self, k: usize) {
        if let Source::Map { map, index } = &self.source {
            if let Some(c) = index.chunks.get(k) {
                release(map, c.base as usize, c.end as usize);
            }
        }
    }

    pub fn release_all(&self) {
        if let Source::Map { map, .. } = &self.source {
            release(map, 0, map.len());
        }
    }

    /// 并行扫描时的行号分块（逻辑行号）。行顺序改动后按固定大小分块。
    fn row_ranges(&self) -> Vec<(usize, usize)> {
        const B: usize = 1 << 15;
        if self.layout.rows.is_none() {
            if let Source::Map { index, .. } = &self.source {
                return index.row_ranges();
            }
        }
        let n = self.n_rows();
        (0..n).step_by(B).map(|s| (s, (s + B).min(n))).collect()
    }
}

// ============================================================
// 字段解析（不依赖 csv::Reader，单行零拷贝扫描）
// ============================================================

/// 去掉行尾的 \r / \n（以及记录后紧跟的空行）。
fn trim_eol(b: &[u8]) -> &[u8] {
    let mut end = b.len();
    while end > 0 && (b[end - 1] == b'\n' || b[end - 1] == b'\r') {
        end -= 1;
    }
    &b[..end]
}

/// 逐个字段回调 (列号, 原始字节, 是否带引号)。回调返回 false 时停止。
fn for_each_field(b: &[u8], delim: u8, mut f: impl FnMut(usize, &[u8], bool) -> bool) {
    let b = trim_eol(b);
    if b.is_empty() {
        return;
    }
    let mut i = 0usize;
    let mut col = 0usize;
    loop {
        let quoted = i < b.len() && b[i] == b'"';
        let (field, next) = if quoted {
            // 找闭合引号（"" 是转义），再找其后的分隔符
            let mut j = i + 1;
            loop {
                match memchr::memchr(b'"', &b[j..]) {
                    Some(q) if j + q + 1 < b.len() && b[j + q + 1] == b'"' => j += q + 2,
                    Some(q) => {
                        j += q + 1;
                        break;
                    }
                    None => {
                        j = b.len();
                        break;
                    }
                }
            }
            match memchr::memchr(delim, &b[j..]) {
                Some(d) => (&b[i + 1..j + d], Some(j + d + 1)),
                None => (&b[i + 1..], None),
            }
        } else {
            match memchr::memchr(delim, &b[i..]) {
                Some(d) => (&b[i..i + d], Some(i + d + 1)),
                None => (&b[i..], None),
            }
        };
        if !f(col, field, quoted) {
            return;
        }
        match next {
            Some(n) => {
                i = n;
                col += 1;
            }
            None => return,
        }
    }
}

fn bytes_to_string(b: &[u8]) -> String {
    match std::str::from_utf8(b) {
        Ok(s) => s.to_string(),
        Err(_) => String::from_utf8_lossy(b).into_owned(),
    }
}

/// 把字段原始字节还原成文本：带引号时去掉闭合引号、"" → "。
fn materialize(raw: &[u8], quoted: bool) -> String {
    if !quoted {
        return bytes_to_string(raw);
    }
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        match memchr::memchr(b'"', &raw[i..]) {
            Some(q) => {
                out.extend_from_slice(&raw[i..i + q]);
                let qp = i + q;
                if qp + 1 < raw.len() && raw[qp + 1] == b'"' {
                    out.push(b'"');
                    i = qp + 2;
                } else {
                    // 闭合引号：其后到分隔符之间的字符原样保留
                    out.extend_from_slice(&raw[qp + 1..]);
                    break;
                }
            }
            None => {
                out.extend_from_slice(&raw[i..]);
                break;
            }
        }
    }
    bytes_to_string(&out)
}

pub fn split_fields(b: &[u8], delim: u8) -> Vec<String> {
    let mut out = Vec::new();
    for_each_field(b, delim, |_, raw, q| {
        out.push(materialize(raw, q));
        true
    });
    out
}

fn nth_field(b: &[u8], delim: u8, col: usize) -> Option<String> {
    let mut out = None;
    for_each_field(b, delim, |c, raw, q| {
        if c == col {
            out = Some(materialize(raw, q));
            false
        } else {
            true
        }
    });
    out
}

fn decode_gb(b: &[u8]) -> Cow<'_, str> {
    encoding_rs::GB18030.decode_without_bom_handling(b).0
}

/// 解析一行。GB18030 先整行解码再切分（其双字节尾字节可能与 | 等分隔符相同）。
fn parse_row(b: &[u8], delim: u8, gb: bool) -> Vec<String> {
    if gb {
        split_fields(decode_gb(b).as_bytes(), delim)
    } else {
        split_fields(b, delim)
    }
}

// ============================================================
// 加载：mmap + 并行建行索引
// ============================================================

/// 流式加载的一批数据或状态。
pub enum LoadEvent {
    /// 已解析表头 / 编码 / 分隔符，可以立即建标签页（此时还没有行）。
    Meta(Arc<CsvData>),
    /// 新的一块行索引 + 最新列宽估算 + 最大列数 + 已扫描字节数。
    Rows { chunk: Arc<IndexChunk>, widths: Vec<f32>, n_cols: usize, bytes_done: u64 },
    /// 全部完成，附带总耗时（毫秒）。
    Done { parse_ms: u128 },
    Failed(String),
}

fn is_blank(b: &[u8]) -> bool {
    b.iter().all(|&c| c == b'\r')
}

/// 扫描一块字节，记录每条记录（引号外换行分隔）的起点，同时统计字段数。
fn scan_chunk(all: &[u8], start: usize, end: usize, delim: u8) -> Result<IndexChunk, String> {
    let body = &all[start..end];
    if body.len() > u32::MAX as usize {
        return Err(t("存在超过 4GB 的单条记录，无法建立索引", "A single record exceeds 4 GB; cannot build the row index").into());
    }
    let mut rel: Vec<u32> = Vec::with_capacity(body.len() / 96 + 16);
    let (mut in_q, mut row_start, mut fields, mut max_fields) = (false, 0usize, 1usize, 0usize);
    for p in memchr::memchr3_iter(b'"', b'\n', delim, body) {
        let c = body[p];
        if c == b'"' {
            in_q = !in_q;
        } else if in_q {
            continue;
        } else if c == b'\n' {
            if !is_blank(&body[row_start..p]) {
                rel.push(row_start as u32);
                max_fields = max_fields.max(fields);
            }
            row_start = p + 1;
            fields = 1;
        } else {
            fields += 1;
        }
    }
    if row_start < body.len() && !is_blank(&body[row_start..]) {
        rel.push(row_start as u32);
        max_fields = max_fields.max(fields);
    }
    rel.shrink_to_fit();
    Ok(IndexChunk { base: start as u64, end: end as u64, rel: Arc::new(rel), max_fields })
}

/// 从 from 开始找到第一条记录的结束位置（引号外换行之后）。
fn record_end(all: &[u8], from: usize) -> usize {
    let mut in_q = false;
    for p in memchr::memchr2_iter(b'"', b'\n', &all[from..]) {
        if all[from + p] == b'"' {
            in_q = !in_q;
        } else if !in_q {
            return from + p + 1;
        }
    }
    all.len()
}

/// 块大小：首块小（首屏尽快出现），其余约 64MB。
const FIRST_CHUNK: usize = 4 << 20;
const CHUNK: usize = 64 << 20;

/// 在后台线程加载 CSV：先发 Meta，再按文件顺序逐块发 Rows，最后 Done。
pub fn stream_csv(path: PathBuf, tx: async_channel::Sender<LoadEvent>) {
    stream_with(&path, &tx, FIRST_CHUNK, CHUNK);
}

fn stream_with(path: &Path, tx: &async_channel::Sender<LoadEvent>, first: usize, per: usize) {
    let t0 = std::time::Instant::now();
    let send = |ev: LoadEvent| {
        let _ = tx.send_blocking(ev);
    };
    let fail = |msg: String| {
        let _ = tx.send_blocking(LoadEvent::Failed(msg));
    };
    let file = match std::fs::File::open(path) {
        Ok(f) => f,
        Err(e) => return fail(format!("{e:#}")),
    };
    let file_len = file.metadata().map(|m| m.len()).unwrap_or(0);
    if file_len == 0 {
        return fail(t("文件为空", "The file is empty").into());
    }
    let map = match unsafe { memmap2::Mmap::map(&file) } {
        Ok(m) => Arc::new(m),
        Err(e) => return fail(tf!("无法映射文件：{e:#}", "Cannot map the file: {e:#}")),
    };
    drop(file);
    let all: &[u8] = &map;
    let bom = if all.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    let encoding = detect_encoding(&all[bom..]);
    let gb = encoding != "UTF-8";
    let sample = &all[bom..all.len().min(bom + 65536)];
    let delimiter = if gb {
        sniff_delimiter(&decode_gb(sample))
    } else {
        sniff_delimiter(&String::from_utf8_lossy(sample))
    };
    let delim = delimiter as u8;

    // 表头：跳过开头空行
    let mut hstart = bom;
    while hstart < all.len() && (all[hstart] == b'\n' || all[hstart] == b'\r') {
        hstart += 1;
    }
    if hstart >= all.len() {
        return fail(t("文件为空", "The file is empty").into());
    }
    let hend = record_end(all, hstart);
    let mut headers = parse_row(&all[hstart..hend], delim, gb);
    let mut body_start = hend;
    // 只有一行：它是唯一的数据行，表头用占位列名
    if !all[hend..].iter().any(|&c| c != b'\r' && c != b'\n') {
        headers = (1..=headers.len().max(1)).map(|i| tf!("列{i}", "Column {i}")).collect();
        body_start = hstart;
    }
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| t("未命名.csv", "untitled.csv").into());
    let mut widths = measure_columns(&headers, &[]);
    let meta = CsvData {
        path: Some(path.to_path_buf()),
        name,
        n_cols: headers.len().max(1),
        headers: headers.clone(),
        source: Source::Map { map: map.clone(), index: RowIndex::default() },
        edits: Edits::new(),
        file_len,
        parse_ms: 0,
        delimiter,
        encoding,
        col_widths: widths.clone(),
        layout: Layout::default(),
    };
    send(LoadEvent::Meta(Arc::new(meta)));

    let body = &all[body_start..];
    let cuts = split_record_bounds(body, first, per, &|s, e| release(&map, body_start + s, body_start + e));
    let n_chunks = cuts.len() - 1;
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 24).min(n_chunks);
    let next = AtomicUsize::new(0);
    let map_ref: &memmap2::Mmap = &map;
    let (rtx, rrx) = async_channel::unbounded::<(usize, Result<IndexChunk, String>)>();
    let mut n_cols = headers.len().max(1);
    let ok = std::thread::scope(|scope| {
        for _ in 0..threads {
            let rtx = rtx.clone();
            let next = &next;
            let cuts = &cuts;
            scope.spawn(move || loop {
                let ci = next.fetch_add(1, AtOrd::Relaxed);
                if ci >= n_chunks {
                    break;
                }
                let (s, e) = (body_start + cuts[ci], body_start + cuts[ci + 1]);
                let res = scan_chunk(all, s, e, delim);
                release(map_ref, s, e);
                if rtx.send_blocking((ci, res)).is_err() {
                    break;
                }
            });
        }
        drop(rtx);
        // 各块并行扫描、乱序完成：按块号缓存，再按文件顺序推给界面。
        let mut pending: std::collections::HashMap<usize, IndexChunk> = Default::default();
        let mut want = 0usize;
        while want < n_chunks {
            let Ok((ci, res)) = rrx.recv_blocking() else {
                break;
            };
            match res {
                Ok(c) => {
                    pending.insert(ci, c);
                }
                Err(e) => {
                    next.store(n_chunks, AtOrd::Relaxed);
                    fail(e);
                    return false;
                }
            }
            while let Some(chunk) = pending.remove(&want) {
                n_cols = n_cols.max(chunk.max_fields);
                // 抽样估算列宽：每块最多解析 64 行
                let step = (chunk.len() / 64).max(1);
                let sample: Vec<Vec<String>> = (0..chunk.len())
                    .step_by(step)
                    .map(|i| {
                        let (s, e) = chunk.span(i);
                        parse_row(&all[s..e], delim, gb)
                    })
                    .collect();
                push_widths(&mut widths, n_cols, &sample);
                let bytes_done = chunk.end;
                send(LoadEvent::Rows { chunk: Arc::new(chunk), widths: widths.clone(), n_cols, bytes_done });
                want += 1;
            }
        }
        true
    });
    if ok {
        send(LoadEvent::Done { parse_ms: t0.elapsed().as_millis() });
    }
}

/// 把字节切块：首块约 first 字节，其余约 per 字节；切点对齐到“引号外（引号计数为偶）的换行之后”。
/// 返回含 0 与 len 的边界数组。
fn split_record_bounds(body: &[u8], first: usize, per: usize, done: &(dyn Fn(usize, usize) + Sync)) -> Vec<usize> {
    let len = body.len();
    if len < 2 {
        return vec![0, len];
    }
    const BLK: usize = 1 << 20;
    let nblk = len.div_ceil(BLK);
    // 每 1MB 统计引号数量（多线程并行），再求前缀和。
    let mut counts = vec![0u32; nblk];
    let threads = std::thread::available_parallelism().map(|v| v.get()).unwrap_or(4).clamp(1, 16);
    let chunk_n = nblk.div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (ti, chunk) in counts.chunks_mut(chunk_n).enumerate() {
            scope.spawn(move || {
                for (j, c) in chunk.iter_mut().enumerate() {
                    let bi = ti * chunk_n + j;
                    let s = bi * BLK;
                    let e = ((bi + 1) * BLK).min(len);
                    *c = memchr::memchr_iter(b'"', &body[s..e]).count() as u32;
                }
                let lo = ti * chunk_n * BLK;
                done(lo.min(len), ((ti * chunk_n + chunk.len()) * BLK).min(len));
            });
        }
    });
    let mut prefix = vec![0u64; nblk + 1];
    for i in 0..nblk {
        prefix[i + 1] = prefix[i] + counts[i] as u64;
    }
    let mut targets = Vec::new();
    let mut t = first.max(1);
    while t < len {
        targets.push(t);
        t += per.max(1);
    }
    let mut cuts = vec![0usize];
    for target in targets {
        if target <= *cuts.last().unwrap() {
            continue;
        }
        let bi = (target / BLK).min(nblk - 1);
        let blk_start = bi * BLK;
        let mut pos = target.max(blk_start);
        let mut quotes = prefix[bi] + memchr::memchr_iter(b'"', &body[blk_start..pos]).count() as u64;
        while pos < len {
            let Some(i) = memchr::memchr2(b'"', b'\n', &body[pos..]) else {
                pos = len;
                break;
            };
            let p = pos + i;
            pos = p + 1;
            if body[p] == b'"' {
                quotes += 1;
            } else if quotes.is_multiple_of(2) {
                break;
            }
        }
        if pos > *cuts.last().unwrap() && pos < len {
            cuts.push(pos);
        }
    }
    cuts.push(len);
    cuts
}

/// 同步加载整份文件（测试 / 工具用）。
#[cfg_attr(not(test), allow(dead_code))]
pub fn load_blocking(path: &Path) -> anyhow::Result<CsvData> {
    load_blocking_with(path, FIRST_CHUNK, CHUNK)
}

#[cfg_attr(not(test), allow(dead_code))]
fn load_blocking_with(path: &Path, first: usize, per: usize) -> anyhow::Result<CsvData> {
    let (tx, rx) = async_channel::unbounded();
    stream_with(path, &tx, first, per);
    drop(tx);
    let mut data: Option<CsvData> = None;
    while let Ok(ev) = rx.recv_blocking() {
        match ev {
            LoadEvent::Meta(m) => data = Some((*m).clone()),
            LoadEvent::Rows { chunk, widths, n_cols, .. } => {
                let d = data.as_mut().unwrap();
                d.push_chunk(chunk, n_cols);
                d.col_widths = widths;
            }
            LoadEvent::Done { parse_ms } => {
                if let Some(d) = data.as_mut() {
                    d.parse_ms = parse_ms;
                }
            }
            LoadEvent::Failed(e) => anyhow::bail!(e),
        }
    }
    data.ok_or_else(|| anyhow::anyhow!(t("没有数据", "No data")))
}

fn push_widths(widths: &mut Vec<f32>, n_cols: usize, rows: &[Vec<String>]) {
    if widths.len() < n_cols {
        widths.resize(n_cols, 110.0);
    }
    for row in rows {
        for (c, cell) in row.iter().enumerate().take(widths.len()) {
            let w = text_px(cell) + 34.0;
            if w > widths[c] {
                widths[c] = w;
            }
        }
    }
    for w in widths.iter_mut() {
        *w = w.clamp(110.0, 420.0);
    }
}

/// 抽样最多 600 行估算列宽。CJK 字符按两倍宽度算。
pub fn measure_columns(headers: &[String], rows: &[Vec<String>]) -> Vec<f32> {
    let n_cols = headers.len().max(1);
    let mut widths = vec![110.0f32; n_cols];
    for (c, h) in headers.iter().enumerate() {
        let w = text_px(h) + 34.0;
        if w > widths[c] {
            widths[c] = w;
        }
    }
    let n = rows.len();
    let step = (n / 600).max(1);
    let mut i = 0;
    while i < n {
        for (c, cell) in rows[i].iter().enumerate().take(n_cols) {
            let w = text_px(cell) + 34.0;
            if w > widths[c] {
                widths[c] = w;
            }
        }
        i += step;
    }
    for w in widths.iter_mut() {
        *w = w.clamp(110.0, 420.0);
    }
    widths
}

fn text_px(s: &str) -> f32 {
    let w: usize = s
        .chars()
        .take(80)
        .map(|ch| if (ch as u32) > 0x2E7F { 2 } else { 1 })
        .sum();
    w as f32 * 8.0
}

/// 探测编码：前 64KB 若是合法 UTF-8 则按 UTF-8，否则回退 GB18030。
fn detect_encoding(bytes: &[u8]) -> &'static str {
    let sample_len = bytes.len().min(65536);
    let mut end = sample_len;
    // 避免截断在多字节字符中间
    while end > 0 && end < bytes.len() && (bytes[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    match std::str::from_utf8(&bytes[..end]) {
        Ok(_) => "UTF-8",
        Err(_) => "GB18030",
    }
}



/// 从首行（引号外）猜分隔符，候选：逗号、制表符、分号、竖线。
fn sniff_delimiter(text: &str) -> char {
    let first_line = text.lines().next().unwrap_or("");
    let mut best = ',';
    let mut best_count = 0usize;
    for cand in [',', '\t', ';', '|'] {
        let mut count = 0usize;
        let mut in_quotes = false;
        for ch in first_line.chars() {
            if ch == '"' {
                in_quotes = !in_quotes;
            } else if ch == cand && !in_quotes {
                count += 1;
            }
        }
        if count > best_count {
            best_count = count;
            best = cand;
        }
    }
    best
}

/// 示例数据：客服会话记录（与设计稿一致），用于 `--demo`。
pub fn demo_data() -> Arc<CsvData> {
    let t0 = std::time::Instant::now();
    const QA_EN: [(&str, &str); 22] = [
        ("How do I change my phone number?", "Hi, you can change it under Account Settings."),
        ("My order still says awaiting shipment", "We found your order; it will ship this afternoon."),
        ("Request a refund", "Open the order details page, tap Request Refund and enter a reason."),
        ("What are the membership benefits?", "Members get exclusive discounts, free shipping and priority support."),
        ("My coupon doesn't work", "Please check that the coupon is still valid and the minimum spend is met."),
        ("How do I track my package?", "You can see live tracking on the My Orders page."),
        ("I forgot my password", "Tap Forgot Password on the sign-in page to reset it."),
        ("Can I get an invoice?", "Sure, please provide your invoice title and tax ID."),
        ("The item is defective", "Sorry for the trouble. Please upload photos of the problem."),
        ("How do I cancel auto-renewal?", "Go to the Member Center and turn it off under Renewal Settings."),
        ("Points redemption rules", "Every 100 points are worth $1. See the Points Store for details."),
        ("Change shipping address", "Please send the new address and we'll verify it for you."),
        ("Can I withdraw my balance?", "Currently the account balance can only be spent on the platform."),
        ("Paid but the order didn't update", "Please wait a moment and refresh the order page. Contact us if it persists."),
        ("How do I contact support?", "You can reach us via live chat or our service hotline."),
        ("Who pays for return shipping?", "The seller covers return shipping for defective items."),
        ("How do I redeem a gift card?", "Open your profile, choose Gift Cards and enter the code."),
        ("Sign-in says account is unusual", "For your security, please complete identity verification first."),
        ("I need a missing item resent", "Please provide your order number and the missing item."),
        ("When will it be back in stock?", "Restock is expected next week; you can set a reminder."),
        ("Which payment methods are supported?", "We support WeChat Pay, Alipay and bank cards."),
        ("When does my membership expire?", "Check your membership validity in the Member Center."),
    ];
    const QA_ZH: [(&str, &str); 22] = [
        ("如何修改绑定手机号？", "您好，请前往「账号设置」中修改绑定手机号。"),
        ("订单一直显示待发货", "已为您查询到订单，预计今天下午发出。"),
        ("申请退款", "请在订单详情页点击「申请退款」并填写原因。"),
        ("会员权益有哪些？", "会员可享受专属折扣、免运费及优先客服等权益。"),
        ("优惠券无法使用", "请确认优惠券是否在有效期内，并满足使用门槛。"),
        ("怎么查看物流信息", "您可以在「我的订单」页面查看实时物流信息。"),
        ("忘记登录密码了", "请点击登录页面的「忘记密码」进行重置。"),
        ("可以开发票吗？", "可以的，请提供您的发票抬头及纳税人识别号。"),
        ("商品有质量问题", "非常抱歉给您带来不便，请上传商品问题照片。"),
        ("如何取消自动续费", "请进入会员中心，点击续费管理即可关闭。"),
        ("积分兑换规则", "每 100 积分可抵扣 1 元，详情请查看积分商城。"),
        ("修改收货地址", "请提供新的收货地址，我们将为您核实。"),
        ("账户余额可以提现吗？", "您好，目前账户余额仅支持平台内消费。"),
        ("支付成功但订单未更新", "请稍等片刻并刷新订单页面，如仍有问题请联系我们。"),
        ("如何联系客服", "您可以通过在线客服或拨打服务热线联系我们。"),
        ("退货运费谁承担？", "因商品质量问题产生的退货运费由商家承担。"),
        ("如何兑换礼品卡", "请进入个人中心，选择礼品卡并输入兑换码。"),
        ("登录提示账号异常", "为了您的账号安全，请先完成身份验证。"),
        ("想要补发商品", "请提供您的订单号和缺失的商品名称。"),
        ("什么时候恢复库存？", "该商品预计下周补货，您可以设置到货提醒。"),
        ("支持哪些支付方式", "目前支持微信支付、支付宝以及银行卡支付。"),
        ("会员到期时间查询", "请在会员中心查看您的会员有效期。"),
    ];
    let en = i18n::is_en();
    let qa = if en { QA_EN } else { QA_ZH };
    let mini = t("微信小程序", "WeChat Mini Program");
    let (done, doing, todo) = (t("已解决", "Resolved"), t("处理中", "In Progress"), t("待跟进", "Pending"));
    let channels = ["Web", "iOS", "Android", mini, "Web", "Android", "iOS", "Web", mini, "iOS", "Android"];
    let statuses = [done, done, doing, done, todo, done, done, doing, done];
    let headers_zh = ["会话 ID", "会话时间", "来源渠道", "用户提问", "首轮回复", "会话状态", "响应时长"];
    let headers_en = ["Session ID", "Time", "Channel", "Question", "First Reply", "Status", "Response Time"];
    let headers: Vec<String> = (if en { headers_en } else { headers_zh })
        .iter()
        .map(|s| s.to_string())
        .collect();
    let n = 129_015usize;
    let mut rows = Vec::with_capacity(n);
    // 基准时间 2026-09-08 14:36:42 UTC，按 13200ms 递减，手工格式化避免依赖 chrono。
    let base_secs: i64 = 1_788_878_202;
    for i in 0..n {
        let secs = base_secs - (i as i64) * 13 - ((i as i64) % 3);
        let (y, m, d) = civil_from_days(secs.div_euclid(86400));
        let tod = secs.rem_euclid(86400);
        let time = format!(
            "{y:04}-{m:02}-{d:02} {:02}:{:02}:{:02}",
            tod / 3600,
            (tod % 3600) / 60,
            tod % 60
        );
        let id = 9_382_167_421i64 - (i as i64) * 5137 - ((i % 7) as i64) * 123;
        rows.push(vec![
            format!("20260908{id}"),
            time,
            channels[i % channels.len()].to_string(),
            qa[i % qa.len()].0.to_string(),
            qa[i % qa.len()].1.to_string(),
            statuses[i % statuses.len()].to_string(),
            format!("{:.1} s", 0.3 + (((i * 17 + 9) % 29) as f64) / 10.0),
        ]);
    }
    let col_widths = if en {
        vec![206.0, 196.0, 190.0, 290.0, 420.0, 138.0, 150.0]
    } else {
        vec![206.0, 196.0, 140.0, 210.0, 270.0, 138.0, 136.0]
    };
    // 估算等价 CSV 体积（UTF-8 字节 + 分隔符 + 换行），用于状态栏展示。
    let mut est: u64 = headers.iter().map(|h| h.len() as u64 + 1).sum::<u64>() + 1;
    for row in &rows {
        est += row.iter().map(|c| c.len() as u64 + 1).sum::<u64>() + 1;
    }
    let mut data = CsvData::from_rows(None, t("客服会话记录.csv", "support_sessions.csv").into(), headers, rows);
    data.col_widths = col_widths;
    data.file_len = est;
    data.parse_ms = t0.elapsed().as_millis();
    Arc::new(data)
}

/// Howard Hinnant 的 civil_from_days 算法：自 1970-01-01 起的天数 -> (年, 月, 日)。
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

/// 行数（换行数 + 1）。
pub fn line_count(s: &str) -> usize {
    if !s.contains(['\n', '\r']) {
        return 1;
    }
    let mut lines = 1usize;
    let mut chars = s.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                lines += 1;
            }
            '\n' => lines += 1,
            _ => {}
        }
    }
    lines
}

/// 单元格的单行预览：换行折成 " ⏎ "、制表符折成空格，最多保留 max_chars 个字符。
/// 避免把几万字的字段整段交给文本排版。
pub fn cell_preview(s: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(max_chars.min(s.len()) + 8);
    let mut chars = s.chars().peekable();
    let mut count = 0usize;
    while let Some(ch) = chars.next() {
        if count >= max_chars {
            out.push('…');
            break;
        }
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push_str(" ⏎ ");
                count += 1;
            }
            '\n' => {
                out.push_str(" ⏎ ");
                count += 1;
            }
            '\t' => {
                out.push(' ');
                count += 1;
            }
            _ => {
                out.push(ch);
                count += 1;
            }
        }
    }
    out
}

/// 截取详情预览文本：超过 max_chars 时截断并标记。
pub fn detail_text(s: &str, max_chars: usize) -> (String, bool) {
    match s.char_indices().nth(max_chars) {
        Some((byte_idx, _)) => (s[..byte_idx].to_string(), true),
        None => (s.to_string(), false),
    }
}

pub fn is_multiline(s: &str) -> bool {
    s.contains(['\n', '\r'])
}

/// 自然排序（数字按数值比较，忽略大小写）。
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let a = a.trim();
    let b = b.trim();
    if let (Ok(x), Ok(y)) = (a.parse::<f64>(), b.parse::<f64>()) {
        return x.partial_cmp(&y).unwrap_or(Ordering::Equal);
    }
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    let mut ac = ai.next();
    let mut bc = bi.next();
    loop {
        match (ac, bc) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) => {
                if x.is_ascii_digit() && y.is_ascii_digit() {
                    let mut xs = String::from(x);
                    while let Some(&c) = ai.peek() {
                        if c.is_ascii_digit() { xs.push(c); ai.next(); } else { break; }
                    }
                    let mut ys = String::from(y);
                    while let Some(&c) = bi.peek() {
                        if c.is_ascii_digit() { ys.push(c); bi.next(); } else { break; }
                    }
                    let xn = xs.trim_start_matches('0');
                    let yn = ys.trim_start_matches('0');
                    let ord = xn.len().cmp(&yn.len()).then_with(|| xn.cmp(yn));
                    if ord != Ordering::Equal {
                        return ord;
                    }
                } else {
                    let ord = x.to_lowercase().cmp(y.to_lowercase());
                    if ord != Ordering::Equal {
                        return ord;
                    }
                }
                ac = ai.next();
                bc = bi.next();
            }
        }
    }
}

// ============================================================
// 搜索 / 筛选 / 排序（并行、按需解析）
// ============================================================

fn n_threads() -> usize {
    std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 32)
}

/// 把 0..n 个任务分给多个线程，结果按任务顺序返回。
fn par_map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    if n <= 1 {
        return (0..n).map(&f).collect();
    }
    let next = AtomicUsize::new(0);
    let mut slots: Vec<Option<T>> = (0..n).map(|_| None).collect();
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..n_threads().min(n))
            .map(|_| {
                scope.spawn(|| {
                    let mut out = Vec::new();
                    loop {
                        let i = next.fetch_add(1, AtOrd::Relaxed);
                        if i >= n {
                            break;
                        }
                        out.push((i, f(i)));
                    }
                    out
                })
            })
            .collect();
        for h in handles {
            for (i, v) in h.join().unwrap() {
                slots[i] = Some(v);
            }
        }
    });
    slots.into_iter().map(|s| s.unwrap()).collect()
}

/// 多线程稳定排序：各段并行排序后两两归并。
fn par_sort_by<T: Send>(v: Vec<T>, cmp: &(impl Fn(&T, &T) -> Ordering + Sync)) -> Vec<T> {
    let t = n_threads();
    if v.len() < 50_000 || t == 1 {
        let mut v = v;
        v.sort_by(cmp);
        return v;
    }
    let per = v.len().div_ceil(t);
    let mut runs: Vec<Vec<T>> = Vec::new();
    let mut rest = v;
    while rest.len() > per {
        let tail = rest.split_off(per);
        runs.push(rest);
        rest = tail;
    }
    runs.push(rest);
    std::thread::scope(|s| {
        for r in runs.iter_mut() {
            s.spawn(move || r.sort_by(cmp));
        }
    });
    while runs.len() > 1 {
        let mut pairs = Vec::new();
        let mut it = runs.into_iter();
        while let Some(a) = it.next() {
            pairs.push((a, it.next()));
        }
        runs = std::thread::scope(|s| {
            let hs: Vec<_> = pairs
                .into_iter()
                .map(|(a, b)| {
                    s.spawn(move || match b {
                        None => a,
                        Some(b) => {
                            let mut out = Vec::with_capacity(a.len() + b.len());
                            let (mut ia, mut ib) = (a.into_iter().peekable(), b.into_iter().peekable());
                            loop {
                                match (ia.peek(), ib.peek()) {
                                    (Some(x), Some(y)) => {
                                        if cmp(y, x) == Ordering::Less {
                                            out.push(ib.next().unwrap());
                                        } else {
                                            out.push(ia.next().unwrap());
                                        }
                                    }
                                    (Some(_), None) => {
                                        out.extend(ia);
                                        break;
                                    }
                                    (None, _) => {
                                        out.extend(ib);
                                        break;
                                    }
                                }
                            }
                            out
                        }
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
    }
    runs.pop().unwrap_or_default()
}

/// 字节级匹配：先在原始字节里找关键词，命中的行才继续。
/// exact=true 时（UTF-8 文件、关键词不含引号且非 ASCII 字符都无大小写），
/// “字段原始字节中能找到”与“解码后小写包含”完全等价，可直接逐字段判定，无需解码分配；
/// 否则只作预筛（保证不漏），命中后再完整解码校验。
struct Needle {
    finder: Option<memchr::memmem::Finder<'static>>,
    /// 在 ASCII 小写化后的字节上查找
    fold: bool,
    exact: bool,
}

fn caseless(c: char) -> bool {
    c.to_lowercase().eq([c]) && c.to_uppercase().eq([c])
}

impl Needle {
    fn new(needle: &str, gb: bool) -> Self {
        use memchr::memmem::Finder;
        let any = Needle { finder: None, fold: false, exact: false };
        if needle.is_empty() {
            return any;
        }
        let no_quote = !needle.contains('"');
        let non_ascii_caseless = needle.chars().all(|c| c.is_ascii() || caseless(c));
        let has_letters = needle.bytes().any(|b| b.is_ascii_alphabetic());
        // GB18030 的双字节尾字节可能落在 A-Z，ASCII 小写化会破坏中文字节，只有纯 ASCII 关键词可折叠
        if no_quote && non_ascii_caseless && (!gb || needle.is_ascii() || !has_letters) {
            let bytes: Vec<u8> = if gb {
                encoding_rs::GB18030.encode(needle).0.into_owned()
            } else {
                needle.as_bytes().to_vec()
            };
            return Needle { finder: Some(Finder::new(&bytes).into_owned()), fold: has_letters, exact: !gb };
        }
        // 其他情况：取最长一段“无大小写、非引号”的字符做预筛
        let mut best = "";
        for run in needle.split(|c: char| c == '"' || !caseless(c) || (gb && c.is_ascii_alphabetic())) {
            if run.len() > best.len() {
                best = run;
            }
        }
        if best.len() < 2 {
            return any;
        }
        let bytes: Vec<u8> = if gb {
            encoding_rs::GB18030.encode(best).0.into_owned()
        } else {
            best.as_bytes().to_vec()
        };
        Needle { finder: Some(Finder::new(&bytes).into_owned()), fold: false, exact: false }
    }

    /// hay：原始字节；low：ASCII 小写化后的同长字节（fold 模式使用）。
    fn find(&self, hay: &[u8], low: &[u8]) -> bool {
        match &self.finder {
            None => true,
            Some(f) => f.find(if self.fold { low } else { hay }).is_some(),
        }
    }
}

fn contains_lower(s: &str, needle: &str) -> bool {
    if s.is_ascii() {
        s.len() >= needle.len() && s.to_ascii_lowercase().contains(needle)
    } else {
        s.to_lowercase().contains(needle)
    }
}

/// 计算可见行顺序：全局搜索 + 列筛选 + 排序（后台线程执行）。
/// 返回 None 表示无筛选无排序（全部行、原顺序），省掉一个与行数等长的数组。
pub fn compute_view(
    data: &CsvData,
    query: &str,
    filter_col: Option<usize>,
    filter_text: &str,
    sort_col: Option<usize>,
    sort_desc: bool,
) -> Option<Vec<u32>> {
    let q = query.trim().to_lowercase();
    let ft = filter_text.trim().to_lowercase();
    let fcol = filter_col.filter(|_| !ft.is_empty());
    if q.is_empty() && fcol.is_none() && sort_col.is_none() {
        return None;
    }
    let ranges = data.row_ranges();
    let gb = data.gb();
    let delim = data.delimiter as u8;

    let rows: Vec<u32> = if q.is_empty() && fcol.is_none() {
        (0..data.n_rows() as u32).collect()
    } else {
        let nq = Needle::new(&q, gb);
        let nf = Needle::new(&ft, gb);
        let need_fold = nq.fold || nf.fold;
        par_map(ranges.len(), |k| {
            let (lo, hi) = ranges[k];
            let mut out = Vec::new();
            let mut low: Vec<u8> = Vec::new();
            for li in lo..hi {
                // 逻辑行号 → 行 id（映射区的原始行 / 覆盖层键）
                let Some(raw) = data.row_id(li) else { continue };
                let raw = raw as usize;
                let edited = data.edits.contains_key(&(raw as u32));
                if !edited {
                    if let Some(b) = data.row_bytes(raw) {
                        low.clear();
                        if need_fold {
                            low.extend(b.iter().map(u8::to_ascii_lowercase));
                        }
                        if !nq.find(b, &low) || !nf.find(b, &low) {
                            continue;
                        }
                        // UTF-8 未修改行：逐字段判定，能用字节匹配就不解码
                        if !gb {
                            let base = b.as_ptr() as usize;
                            let field_hit = |n: &Needle, needle: &str, f: &[u8], quoted: bool| -> bool {
                                if n.exact {
                                    let off = f.as_ptr() as usize - base;
                                    n.find(f, if n.fold { &low[off..off + f.len()] } else { f })
                                } else {
                                    contains_lower(&materialize(f, quoted), needle)
                                }
                            };
                            let mut ok_f = fcol.is_none();
                            let mut ok_q = q.is_empty();
                            for_each_field(b, delim, |c, f, quoted| {
                                if !ok_f && Some(c) == fcol {
                                    ok_f = field_hit(&nf, &ft, f, quoted);
                                    if !ok_f {
                                        return false;
                                    }
                                }
                                if !ok_q && field_hit(&nq, &q, f, quoted) {
                                    ok_q = true;
                                }
                                !(ok_f && ok_q)
                            });
                            if ok_f && ok_q {
                                out.push(li as u32);
                            }
                            continue;
                        }
                    }
                }
                let fields = data.fields(raw);
                if let Some(c) = fcol {
                    let cell = fields.get(c).map(String::as_str).unwrap_or("");
                    if !contains_lower(cell, &ft) {
                        continue;
                    }
                }
                if q.is_empty() || fields.iter().any(|cell| contains_lower(cell, &q)) {
                    out.push(li as u32);
                }
            }
            data.release_chunk(k);
            out
        })
        .concat()
    };

    let Some(col) = sort_col else {
        return Some(rows);
    };
    // 排序键：只取该列（最多 256 字符），数字预先解析
    const KEY_MAX: usize = 256;
    const B: usize = 1 << 16;
    let nblk = rows.len().div_ceil(B);
    let keyed: Vec<(u32, Option<f64>, Box<str>)> = par_map(nblk, |k| {
        rows[k * B..((k + 1) * B).min(rows.len())]
            .iter()
            .map(|&li| {
                let raw = data.row_id(li as usize).unwrap_or(0) as usize;
                let mut s = data.cell(raw, col);
                if let Some((i, _)) = s.char_indices().nth(KEY_MAX) {
                    s.truncate(i);
                }
                (li, s.trim().parse::<f64>().ok(), s.into_boxed_str())
            })
            .collect::<Vec<_>>()
    })
    .concat();
    data.release_all();
    let cmp = |a: &(u32, Option<f64>, Box<str>), b: &(u32, Option<f64>, Box<str>)| {
        let ord = match (a.1, b.1) {
            (Some(x), Some(y)) => x.partial_cmp(&y).unwrap_or(Ordering::Equal),
            _ => natural_cmp(&a.2, &b.2),
        };
        if sort_desc { ord.reverse() } else { ord }
    };
    Some(par_sort_by(keyed, &cmp).into_iter().map(|k| k.0).collect())
}

// ============================================================
// 复制 / 粘贴 / 选区统计
// ============================================================

/// 复制为 TSV（Excel / WPS / 飞书表格粘贴即成表格）时的单元格转义：
/// 含制表符、换行或引号时整体加引号，内部引号写成 ""。
fn tsv_cell(out: &mut String, v: &str) {
    if v.contains(['\t', '\n', '\r', '"']) {
        out.push('"');
        out.push_str(&v.replace('"', "\"\""));
        out.push('"');
    } else {
        out.push_str(v);
    }
}

/// Markdown 表格单元格：| 转义、换行改 <br>。
fn md_cell(out: &mut String, v: &str) {
    let v = v.replace("\r\n", "\n").replace('\r', "\n");
    out.push_str(&v.replace('|', "\\|").replace('\n', "<br>"));
}

/// 生成复制文本。markdown=false 输出 TSV（行以 \r\n 分隔，与 Excel 一致）；
/// headers 为 Some 时在首行附表头（Markdown 总是带表头）。超过 max_bytes 返回 Err。
pub fn copy_text(
    data: &CsvData,
    raws: impl Iterator<Item = usize>,
    cols: &[usize],
    headers: Option<&[String]>,
    markdown: bool,
    max_bytes: usize,
) -> Result<String, String> {
    let mut out = String::new();
    let line = |out: &mut String, cells: &mut dyn Iterator<Item = &str>| {
        if markdown {
            out.push('|');
            for v in cells {
                out.push(' ');
                md_cell(out, v);
                out.push_str(" |");
            }
        } else {
            for (i, v) in cells.enumerate() {
                if i > 0 {
                    out.push('\t');
                }
                tsv_cell(out, v);
            }
        }
        out.push_str(if markdown { "\n" } else { "\r\n" });
    };
    if let Some(h) = headers {
        line(&mut out, &mut h.iter().map(String::as_str));
        if markdown {
            out.push('|');
            for _ in cols {
                out.push_str(" --- |");
            }
            out.push('\n');
        }
    }
    for raw in raws {
        let row = data.row(raw);
        line(&mut out, &mut cols.iter().map(|c| row.get(*c).map(String::as_str).unwrap_or("")));
        if out.len() > max_bytes {
            return Err(tf!("内容超过 {} MB，请缩小选区", "Content exceeds {} MB; please select a smaller range", max_bytes >> 20));
        }
    }
    // 去掉末尾换行：粘贴到单行输入框时不多出空行
    while out.ends_with('\n') || out.ends_with('\r') {
        out.pop();
    }
    Ok(out)
}

/// 解析剪贴板里的表格文本（TSV，兼容 Excel 的引号规则）。纯文本无制表符时即一个单元格或一列。
pub fn parse_tsv(text: &str) -> Vec<Vec<String>> {
    let text = text.strip_suffix("\r\n").or_else(|| text.strip_suffix('\n')).unwrap_or(text);
    let mut rows: Vec<Vec<String>> = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let mut cur = String::new();
    let mut chars = text.chars().peekable();
    let mut at_start = true;
    while let Some(ch) = chars.next() {
        if at_start && ch == '"' {
            // 引号字段：直到「引号后紧跟制表符 / 换行 / 结尾」
            let mut buf = String::new();
            let mut closed = false;
            while let Some(c) = chars.next() {
                if c == '"' {
                    match chars.peek() {
                        Some('"') => {
                            buf.push('"');
                            chars.next();
                        }
                        None | Some('\t') | Some('\n') | Some('\r') => {
                            closed = true;
                            break;
                        }
                        _ => buf.push('"'),
                    }
                } else {
                    buf.push(c);
                }
            }
            if closed {
                cur.push_str(&buf);
            } else {
                // 不成对的引号：按原文处理
                cur.push('"');
                cur.push_str(&buf);
            }
            at_start = false;
            continue;
        }
        at_start = false;
        match ch {
            '\t' => {
                row.push(std::mem::take(&mut cur));
                at_start = true;
            }
            '\r' | '\n' => {
                if ch == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut cur));
                rows.push(std::mem::take(&mut row));
                at_start = true;
            }
            c => cur.push(c),
        }
    }
    row.push(cur);
    rows.push(row);
    rows
}

/// 选区统计（类似 Excel 状态栏）：非空单元格数、数值个数、求和、最小、最大。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub filled: usize,
    pub numeric: usize,
    pub sum: f64,
    pub min: f64,
    pub max: f64,
}

/// 解析数值：允许首尾空格、千分位逗号、末尾百分号以外的普通数字。
pub fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() || t.len() > 64 {
        return None;
    }
    let t: Cow<str> = if t.contains(',') { Cow::Owned(t.replace(',', "")) } else { Cow::Borrowed(t) };
    let v = t.parse::<f64>().ok()?;
    v.is_finite().then_some(v)
}

pub fn range_stats(data: &CsvData, raws: impl Iterator<Item = usize>, cols: &[usize]) -> Stats {
    let mut st = Stats { min: f64::INFINITY, max: f64::NEG_INFINITY, ..Default::default() };
    for raw in raws {
        let row = data.row(raw);
        for c in cols {
            let v = row.get(*c).map(String::as_str).unwrap_or("");
            if v.trim().is_empty() {
                continue;
            }
            st.filled += 1;
            if let Some(n) = parse_number(v) {
                st.numeric += 1;
                st.sum += n;
                st.min = st.min.min(n);
                st.max = st.max.max(n);
            }
        }
    }
    st
}

// ============================================================
// 保存
// ============================================================

/// 保存后的新文件：映射与重建好的行索引（行号不变，可直接替换）。
pub struct Saved {
    pub map: Arc<memmap2::Mmap>,
    pub index: RowIndex,
    pub file_len: u64,
    pub path: PathBuf,
    /// 新文件的表头（结构修改后可能新增 / 重排列）
    pub headers: Vec<String>,
    /// 新文件的列数
    pub n_cols: usize,
    /// 保存时把结构（行 / 列顺序、新增行列）写进了文件
    pub structural: bool,
    /// 新文件各逻辑行对应的旧行 id（结构保存时用于迁移保存期间的新修改）
    pub row_ids: Vec<u32>,
    /// 新文件各列对应的旧列 id
    pub col_ids: Vec<u32>,
}

fn join_fields(fields: &[String], delim: char) -> String {
    let mut out = String::new();
    for (i, f) in fields.iter().enumerate() {
        if i > 0 {
            out.push(delim);
        }
        let need = f.contains([delim, '"', '\n', '\r']) || (fields.len() == 1 && f.is_empty());
        if need {
            out.push('"');
            out.push_str(&f.replace('"', "\"\""));
            out.push('"');
        } else {
            out.push_str(f);
        }
    }
    out
}

fn trailing_eol(b: &[u8]) -> &[u8] {
    &b[trim_eol(b).len()..]
}

/// 覆盖保存到原文件：先写临时文件再原子替换。
/// 未修改的行从映射区整段拷贝（保留原编码、换行符与空行），修改过的行按原编码重新序列化。
pub fn save_csv(data: &CsvData) -> anyhow::Result<Saved> {
    let Some(path) = data.path.as_ref() else {
        anyhow::bail!(t("示例数据不支持保存", "Sample data cannot be saved"));
    };
    save_to(data, path)
}

/// 另存为：写到新路径（不覆盖原文件），返回新文件的映射。
pub fn save_csv_as(data: &CsvData, target: &Path) -> anyhow::Result<Saved> {
    save_to(data, target)
}

fn save_to(data: &CsvData, target: &Path) -> anyhow::Result<Saved> {
    if !data.is_mapped() || (data.is_structural() && !data.effectively_plain()) {
        save_structural(data, target)
    } else {
        save_plain(data, target)
    }
}

fn temp_beside(target: &Path) -> PathBuf {
    let mut name = target.file_name().map(|s| s.to_os_string()).unwrap_or_default();
    name.push(".rustcsv.tmp");
    target.with_file_name(name)
}

fn finish_file(tmp: &Path, target: &Path, len: u64) -> anyhow::Result<Arc<memmap2::Mmap>> {
    // Windows 上可以替换仍被映射的旧文件；旧映射在被释放前继续可读。
    std::fs::rename(tmp, target)?;
    let f = std::fs::File::open(target)?;
    let new_map = Arc::new(unsafe { memmap2::Mmap::map(&f)? });
    anyhow::ensure!(new_map.len() as u64 == len, "{}", t("保存后文件长度不一致", "File length mismatch after saving"));
    Ok(new_map)
}

/// 无结构修改：整块复用未改动的行索引，写到 target（原文件或另存目标）。
fn save_plain(data: &CsvData, target: &Path) -> anyhow::Result<Saved> {
    let Source::Map { map, index } = &data.source else {
        anyhow::bail!(t("该数据不支持保存", "This data cannot be saved"));
    };
    let all: &[u8] = map;
    let tmp = temp_beside(target);
    let file = std::fs::File::create(&tmp)?;
    let mut w = std::io::BufWriter::with_capacity(8 << 20, file);
    let first_base = index.chunks.first().map(|c| c.base as usize).unwrap_or(all.len());
    w.write_all(&all[..first_base])?;
    let mut pos = first_base as u64;
    let mut new_index = RowIndex::default();
    for (k, chunk) in index.chunks.iter().enumerate() {
        let lo = index.starts[k] as u32;
        let hi = lo + chunk.len() as u32;
        let new_base = pos;
        if data.edits.range(lo..hi).next().is_none() {
            // 整块未修改：一次拷贝，行偏移原样复用
            w.write_all(&all[chunk.base as usize..chunk.end as usize])?;
            pos += chunk.end - chunk.base;
            new_index.push(Arc::new(IndexChunk {
                base: new_base,
                end: pos,
                rel: chunk.rel.clone(),
                max_fields: chunk.max_fields,
            }));
            release(map, chunk.base as usize, chunk.end as usize);
            continue;
        }
        let mut rel = Vec::with_capacity(chunk.len());
        let lead = chunk.rel[0] as usize;
        w.write_all(&all[chunk.base as usize..chunk.base as usize + lead])?;
        pos += lead as u64;
        for i in 0..chunk.len() {
            let (s, e) = chunk.span(i);
            rel.push((pos - new_base) as u32);
            let raw = lo + i as u32;
            if data.edits.contains_key(&raw) {
                let line = join_fields(&data.row(raw as usize), data.delimiter);
                let bytes: Cow<[u8]> = if data.gb() {
                    encoding_rs::GB18030.encode(&line).0
                } else {
                    Cow::Borrowed(line.as_bytes())
                };
                let eol = trailing_eol(&all[s..e]);
                w.write_all(&bytes)?;
                w.write_all(eol)?;
                pos += (bytes.len() + eol.len()) as u64;
            } else {
                w.write_all(&all[s..e])?;
                pos += (e - s) as u64;
            }
        }
        if pos - new_base > u32::MAX as u64 {
            anyhow::bail!(t("保存后单块超过 4GB", "A chunk exceeds 4 GB after saving"));
        }
        new_index.push(Arc::new(IndexChunk { base: new_base, end: pos, rel: Arc::new(rel), max_fields: chunk.max_fields }));
        release(map, chunk.base as usize, chunk.end as usize);
    }
    // 尾部（无数据行时即整份文件剩余部分）
    let last_end = index.chunks.last().map(|c| c.end as usize).unwrap_or(first_base);
    w.write_all(&all[last_end..])?;
    pos += (all.len() - last_end) as u64;
    let file = w.into_inner().map_err(|e| anyhow::anyhow!("{e}"))?;
    file.sync_all()?;
    drop(file);
    let new_map = finish_file(&tmp, target, pos)?;
    Ok(Saved {
        map: new_map,
        index: new_index,
        file_len: pos,
        path: target.to_path_buf(),
        headers: data.headers.clone(),
        n_cols: data.n_cols,
        structural: false,
        row_ids: (0..data.source_rows() as u32).collect(),
        col_ids: (0..data.n_cols as u32).collect(),
    })
}

/// 结构修改后的保存：按当前行 / 列顺序整表重写。
/// 未修改的原始行仍整段拷贝原始字节（保留编码与换行），其余行重新序列化。
fn save_structural(data: &CsvData, target: &Path) -> anyhow::Result<Saved> {
    const SAVE_CHUNK: u64 = 64 << 20;
    struct W {
        w: std::io::BufWriter<std::fs::File>,
        pos: u64,
        base: u64,
        rel: Vec<u32>,
        index: RowIndex,
        max_fields: usize,
    }
    impl W {
        fn begin(&mut self) -> anyhow::Result<()> {
            if self.rel.is_empty() {
                self.base = self.pos;
            }
            if self.pos - self.base > u32::MAX as u64 {
                anyhow::bail!(t("保存后单块超过 4GB", "A chunk exceeds 4 GB after saving"));
            }
            self.rel.push((self.pos - self.base) as u32);
            Ok(())
        }
        fn end(&mut self) {
            if self.pos - self.base >= SAVE_CHUNK {
                let rel = std::mem::take(&mut self.rel);
                self.index.push(Arc::new(IndexChunk { base: self.base, end: self.pos, rel: Arc::new(rel), max_fields: self.max_fields }));
            }
        }
        fn finish(mut self) -> anyhow::Result<(RowIndex, u64)> {
            if !self.rel.is_empty() {
                let rel = std::mem::take(&mut self.rel);
                self.index.push(Arc::new(IndexChunk { base: self.base, end: self.pos, rel: Arc::new(rel), max_fields: self.max_fields }));
            }
            let file = self.w.into_inner().map_err(|e| anyhow::anyhow!("{e}"))?;
            file.sync_all()?;
            Ok((self.index, self.pos))
        }
    }
    let rows: Vec<u32> = data.rows_vec();
    let cols: Vec<u32> = data.cols_vec();
    let n_cols = cols.len();
    let headers: Vec<String> = cols.iter().map(|&c| data.header(c)).collect();
    let tmp = temp_beside(target);
    let file = std::fs::File::create(&tmp)?;
    let mut w = W {
        w: std::io::BufWriter::with_capacity(4 << 20, file),
        pos: 0,
        base: 0,
        rel: Vec::new(),
        index: RowIndex::default(),
        max_fields: n_cols,
    };
    let write_line = |w: &mut W, line: &str| -> anyhow::Result<()> {
        let bytes: Cow<[u8]> = if data.gb() { encoding_rs::GB18030.encode(line).0 } else { Cow::Borrowed(line.as_bytes()) };
        w.w.write_all(&bytes)?;
        w.pos += bytes.len() as u64;
        Ok(())
    };
    match &data.source {
        Source::Map { map, index } => {
            let all: &[u8] = map;
            let first_base = index.chunks.first().map(|c| c.base as usize).unwrap_or(all.len());
            let bom = all.starts_with(&[0xEF, 0xBB, 0xBF]);
            if bom {
                w.w.write_all(&all[..3])?;
                w.pos += 3;
            }
            let header_raw = &all[if bom { 3 } else { 0 }..first_base];
            let eol: &[u8] = if header_raw.ends_with(b"\r\n") { b"\r\n" } else { b"\n" };
            let header_line = join_fields(&headers, data.delimiter);
            let hb: Cow<[u8]> = if data.gb() { encoding_rs::GB18030.encode(&header_line).0 } else { Cow::Borrowed(header_line.as_bytes()) };
            w.w.write_all(&hb)?;
            w.w.write_all(eol)?;
            w.pos += (hb.len() + eol.len()) as u64;
            let src_rows = data.source_rows();
            // 列顺序未改动时，未修改的原始行可以直接拷贝原始字节（保留原编码与引号写法）
            let same_cols = data.layout.cols.is_none();
            for &id in &rows {
                w.begin()?;
                let idu = id as usize;
                if same_cols && idu < src_rows && !data.edits.contains_key(&id) {
                    if let Some((s, e)) = index.span(idu) {
                        let body = trim_eol(&all[s..e]);
                        w.w.write_all(body)?;
                        w.w.write_all(eol)?;
                        w.pos += (body.len() + eol.len()) as u64;
                        w.end();
                        continue;
                    }
                }
                let full = data.row(idu);
                let fields: Vec<String> = cols
                    .iter()
                    .map(|&c| full.get(c as usize).cloned().unwrap_or_default())
                    .collect();
                let line = join_fields(&fields, data.delimiter);
                write_line(&mut w, &line)?;
                w.w.write_all(eol)?;
                w.pos += eol.len() as u64;
                w.end();
            }
        }
        Source::Mem(_) => {
            let header_line = join_fields(&headers, data.delimiter);
            write_line(&mut w, &header_line)?;
            w.w.write_all(b"\n")?;
            w.pos += 1;
            for &id in &rows {
                w.begin()?;
                let full = data.row(id as usize);
                let fields: Vec<String> = cols
                    .iter()
                    .map(|&c| full.get(c as usize).cloned().unwrap_or_default())
                    .collect();
                let line = join_fields(&fields, data.delimiter);
                write_line(&mut w, &line)?;
                w.w.write_all(b"\n")?;
                w.pos += 1;
                w.end();
            }
        }
    }
    let (new_index, len) = w.finish()?;
    data.release_all();
    let new_map = finish_file(&tmp, target, len)?;
    Ok(Saved {
        map: new_map,
        index: new_index,
        file_len: len,
        path: target.to_path_buf(),
        headers,
        n_cols,
        structural: true,
        row_ids: rows,
        col_ids: cols,
    })
}

/// 导出：按给定的行（行 id，按导出顺序）与列（列 id，按导出顺序）写出 CSV（UTF-8 带 BOM）。
/// 总是写表头。返回写入的字节数。
pub fn export_csv(data: &CsvData, target: &Path, rows: &[u32], cols: &[u32]) -> anyhow::Result<u64> {
    let tmp = temp_beside(target);
    let file = std::fs::File::create(&tmp)?;
    let mut w = std::io::BufWriter::with_capacity(4 << 20, file);
    let mut pos: u64 = 0;
    w.write_all(&[0xEF, 0xBB, 0xBF])?;
    pos += 3;
    let headers: Vec<String> = cols.iter().map(|&c| data.header(c)).collect();
    let mut line = join_fields(&headers, data.delimiter);
    line.push('\n');
    w.write_all(line.as_bytes())?;
    pos += line.len() as u64;
    for &id in rows {
        let full = data.row(id as usize);
        let fields: Vec<String> = cols.iter().map(|&c| full.get(c as usize).cloned().unwrap_or_default()).collect();
        let mut line = join_fields(&fields, data.delimiter);
        line.push('\n');
        w.write_all(line.as_bytes())?;
        pos += line.len() as u64;
    }
    let file = w.into_inner().map_err(|e| anyhow::anyhow!("{e}"))?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&tmp, target)?;
    data.release_all();
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(rows: Vec<Vec<&str>>) -> CsvData {
        let rows = rows.into_iter().map(|r| r.into_iter().map(String::from).collect()).collect();
        CsvData::from_rows(None, "t".into(), vec!["a".into(), "b".into()], rows)
    }

    fn tmpfile(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join("rustcsv_test");
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        std::fs::write(&p, bytes).unwrap();
        p
    }

    fn all_rows(d: &CsvData) -> Vec<Vec<String>> {
        (0..d.n_rows()).map(|r| d.row(r)).collect()
    }

    #[test]
    fn filter_matches_all_columns_case_insensitive() {
        let d = mem(vec![vec!["Alice", "北京"], vec!["bob", "上海"], vec!["CHARLIE", "alice@example.com"]]);
        assert_eq!(compute_view(&d, "  ALICE ", None, "", None, false), Some(vec![0, 2]));
        assert_eq!(compute_view(&d, "", None, "", None, false), None);
        assert_eq!(compute_view(&d, "不存在", None, "", None, false), Some(vec![]));
        assert_eq!(compute_view(&d, "", Some(1), "上海", None, false), Some(vec![1]));
    }

    #[test]
    fn sort_is_numeric_aware() {
        let d = mem(vec![vec!["item 10"], vec!["item 2"], vec!["item 1"]]);
        assert_eq!(compute_view(&d, "", None, "", Some(0), false), Some(vec![2, 1, 0]));
        assert_eq!(compute_view(&d, "", None, "", Some(0), true), Some(vec![0, 1, 2]));
    }

    #[test]
    fn field_parser_matches_csv_crate() {
        let samples: [&[u8]; 7] = [
            b"a,b,c\n",
            b"\"x,y\",\"he said \"\"hi\"\"\",z\r\n",
            b"\"multi\nline\",2\n\n\n",
            b"a,,\n",
            b"\"\"\n",
            b"only",
            b"\"q\"tail,next\n",
        ];
        for s in samples {
            let mut r = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(s);
            let want: Vec<String> = r.records().next().unwrap().unwrap().iter().map(String::from).collect();
            assert_eq!(split_fields(s, b','), want, "row {:?}", String::from_utf8_lossy(s));
        }
        assert_eq!(nth_field(b"a,\"b,c\",d\n", b',', 1).as_deref(), Some("b,c"));
    }

    #[test]
    fn mapped_load_matches_csv_crate_across_chunks() {
        // 小块（1KB）强制多块并行，覆盖跨块的带引号换行、空行、CRLF
        let mut text = String::from("\u{feff}id,name,note\r\n");
        for i in 0..3000 {
            match i % 4 {
                0 => text.push_str(&format!("{i},用户{i},\"第一行\n第二行，含逗号, 和\"\"引号\"\"\"\r\n")),
                1 => text.push_str(&format!("{i},name-{i},plain\n\n")),
                2 => text.push_str(&format!("{i},\"q{i}\",\n")),
                _ => text.push_str(&format!("{i},x,\"a\r\nb\"\n")),
            }
        }
        let p = tmpfile("mapped.csv", text.as_bytes());
        let d = load_blocking_with(&p, 1024, 1024).unwrap();
        let mut r = csv::ReaderBuilder::new().flexible(true).from_reader(text.trim_start_matches('\u{feff}').as_bytes());
        let want: Vec<Vec<String>> = r.records().map(|x| x.unwrap().iter().map(String::from).collect()).collect();
        assert_eq!(d.headers, vec!["id", "name", "note"]);
        assert!(matches!(&d.source, Source::Map { index, .. } if index.chunks.len() > 10));
        assert_eq!(all_rows(&d), want);
        assert_eq!(d.n_cols, 3);
        // 搜索 / 筛选 / 排序在映射数据上与预期一致
        let hit = compute_view(&d, "NAME-1", None, "", None, false).unwrap();
        assert!(hit.iter().all(|&r| d.cell(r as usize, 1).contains("name-1")));
        assert_eq!(hit.len(), want.iter().filter(|r| r[1].contains("name-1")).count());
        let zh = compute_view(&d, "第二行", None, "", None, false).unwrap();
        assert_eq!(zh.len(), 750);
        let q = compute_view(&d, "", Some(2), "\"引号\"", None, false).unwrap();
        assert_eq!(q.len(), 750);
        let sorted = compute_view(&d, "", None, "", Some(0), true).unwrap();
        assert_eq!(d.cell(sorted[0] as usize, 0), "2999");
        assert_eq!(sorted.len(), 3000);
    }

    #[test]
    fn save_preserves_untouched_bytes_and_encoding() {
        let text = "名称,备注\r\n苹果,\"含\"\"引号\"\",逗号\"\r\n香蕉,\r\n\r\n樱桃,\"多\n行\"\r\n";
        let p = tmpfile("roundtrip.csv", text.as_bytes());
        let mut d = load_blocking(&p).unwrap();
        assert_eq!(d.n_rows(), 3);
        d.set_edit(1, 1, "新的,备注\n第二行".into());
        let saved = save_csv(&d).unwrap();
        let out = std::fs::read_to_string(&p).unwrap();
        assert_eq!(out, "名称,备注\r\n苹果,\"含\"\"引号\"\",逗号\"\r\n香蕉,\"新的,备注\n第二行\"\r\n\r\n樱桃,\"多\n行\"\r\n");
        assert_eq!(saved.index.len(), 3);
        // 用新索引读取结果正确
        d.source = Source::Map { map: saved.map, index: saved.index };
        d.edits.clear();
        assert_eq!(d.cell(1, 1), "新的,备注\n第二行");
        assert_eq!(d.cell(2, 1), "多\n行");
        // 设回原值会移除覆盖层
        d.set_edit(0, 0, "苹果".into());
        assert!(d.edits.is_empty());
        drop(d);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn gb18030_is_decoded_lazily_and_saved_in_gb18030() {
        let (bytes, _, _) = encoding_rs::GB18030.encode("城市,人口\n北京,2189\n上海,2487\n");
        let p = tmpfile("gb.csv", &bytes);
        let mut d = load_blocking(&p).unwrap();
        assert_eq!(d.encoding, "GB18030");
        assert_eq!(d.headers, vec!["城市", "人口"]);
        assert_eq!(d.row(1), vec!["上海", "2487"]);
        assert_eq!(compute_view(&d, "北京", None, "", None, false), Some(vec![0]));
        d.set_edit(0, 0, "广州".into());
        save_csv(&d).unwrap();
        let raw = std::fs::read(&p).unwrap();
        let (txt, _, bad) = encoding_rs::GB18030.decode(&raw);
        assert!(!bad);
        assert_eq!(txt, "城市,人口\n广州,2189\n上海,2487\n");
        drop(d);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn byte_search_agrees_with_naive_search() {
        let mut text = String::from("a,b,c\n");
        let vals = ["Hello 世界", "HELLO", "zzzz不存在的词ZZZZ", "\"引号\"内", "Straße", "ПРИВЕТ мир", "a\nb", "x,y"];
        for i in 0..400 {
            let v = |k: usize| {
                let s = vals[(i * 7 + k * 3) % vals.len()];
                format!("\"{}\"", s.replace('"', "\"\""))
            };
            text.push_str(&format!("{},{},{}\n", v(0), v(1), v(2)));
        }
        let p = tmpfile("needles.csv", text.as_bytes());
        let d = load_blocking(&p).unwrap();
        let naive = |q: &str, fc: Option<usize>, ft: &str| -> Vec<u32> {
            let (q, ft) = (q.trim().to_lowercase(), ft.trim().to_lowercase());
            (0..d.n_rows() as u32)
                .filter(|&r| {
                    let row = d.row(r as usize);
                    let okf = match fc {
                        Some(c) if !ft.is_empty() => row.get(c).map(|s| s.to_lowercase().contains(&ft)).unwrap_or(false),
                        _ => true,
                    };
                    okf && (q.is_empty() || row.iter().any(|s| s.to_lowercase().contains(&q)))
                })
                .collect()
        };
        for q in ["hello", "世界", "ZZZZ不存在", "\"引号\"", "引号\"内", "STRASSE", "straße", "привет", "o 世", "a\nb", ",", "x,y", "不存在的词zz"] {
            assert_eq!(compute_view(&d, q, None, "", None, false).unwrap(), naive(q, None, ""), "query {q:?}");
            assert_eq!(compute_view(&d, "", Some(1), q, None, false).unwrap(), naive("", Some(1), q), "filter {q:?}");
        }
    }

    #[test]
    fn single_row_file_uses_placeholder_headers() {
        let p = tmpfile("single.csv", b"a,b,c");
        let d = load_blocking(&p).unwrap();
        assert_eq!(d.headers, vec!["列1", "列2", "列3"]);
        assert_eq!(d.row(0), vec!["a", "b", "c"]);
    }

    #[test]
    fn split_bounds_respect_quotes() {
        let body = b"a,\"line1\nline2\"\nb,c\nd,e\nf,g\n";
        let cuts = split_record_bounds(body, 4, 6, &|_, _| {});
        assert_eq!(cuts[0], 0);
        assert_eq!(*cuts.last().unwrap(), body.len());
        assert!(cuts.len() > 2);
        for w in cuts.windows(2) {
            let chunk = &body[w[0]..w[1]];
            let mut rdr = csv::ReaderBuilder::new().has_headers(false).flexible(true).from_reader(chunk);
            for r in rdr.records() {
                assert_eq!(r.unwrap().len(), 2, "chunk {:?}", String::from_utf8_lossy(chunk));
            }
        }
    }

    /// 大文件基准（默认忽略）：
    /// RUSTCSV_BENCH=<只读大文件> [RUSTCSV_BENCH_SAVE=<可写入的副本>] cargo test --release bench_big -- --ignored --nocapture
    #[test]
    #[ignore]
    fn bench_big() {
        let t = std::time::Instant::now;
        if let Ok(p) = std::env::var("RUSTCSV_BENCH") {
            let t0 = t();
            let d = load_blocking(Path::new(&p)).unwrap();
            println!("load: {} rows, {} cols, {:?}, index {:.1} MB", d.n_rows(), d.n_cols, t0.elapsed(), d.resident_bytes() as f64 / 1048576.0);
            // 关键词可用环境变量替换为与自己数据相关的词
            let word = std::env::var("RUSTCSV_BENCH_WORD").unwrap_or_else(|_| "的".into());
            let ascii = std::env::var("RUSTCSV_BENCH_ASCII").unwrap_or_else(|_| "ID".into());
            for (label, q, fc, ft, sc) in [
                ("search word", word.as_str(), None, "", None),
                ("search miss", "zzzz不存在的词zzzz", None, "", None),
                ("search ascii-ci", ascii.as_str(), None, "", None),
                ("filter col1", "", Some(1), word.as_str(), None),
                ("sort col1", "", None, "", Some(1)),
                ("filter+sort", "", Some(1), word.as_str(), Some(0)),
            ] {
                let t0 = t();
                let v = compute_view(&d, q, fc, ft, sc, false).map(|v| v.len());
                println!("{label}: {:?} rows in {:?}", v, t0.elapsed());
            }
            let t0 = t();
            for r in (0..d.n_rows()).step_by(d.n_rows() / 1000 + 1) {
                let _ = d.row(r);
            }
            println!("1000 random rows: {:?}", t0.elapsed());
        }
        if let Ok(p) = std::env::var("RUSTCSV_BENCH_SAVE") {
            let p = Path::new(&p);
            let mut d = load_blocking(p).unwrap();
            let n = d.n_rows();
            let before_last = d.row(n - 1);
            d.set_edit(1, 1, "已编辑,含逗号
和换行".into());
            d.set_edit(n / 2, 0, "中间行".into());
            let t0 = t();
            let saved = save_csv(&d).unwrap();
            println!("save {:.0} MB: {:?}", saved.file_len as f64 / 1048576.0, t0.elapsed());
            drop(d);
            let d2 = load_blocking(p).unwrap();
            assert_eq!(d2.n_rows(), n);
            assert_eq!(d2.cell(1, 1), "已编辑,含逗号
和换行");
            assert_eq!(d2.cell(n / 2, 0), "中间行");
            assert_eq!(d2.row(n - 1), before_last);
            println!("save verified");
        }
    }

    #[test]
    fn copy_and_paste_round_trip() {
        let d = mem(vec![
            vec!["普通", "含\t制表"],
            vec!["多\n行", "含\"引号\""],
            vec!["", "a|b"],
        ]);
        let tsv = copy_text(&d, 0..3, &[0, 1], None, false, 1 << 20).unwrap();
        assert_eq!(tsv, "普通\t\"含\t制表\"\r\n\"多\n行\"\t\"含\"\"引号\"\"\"\r\n\ta|b");
        let back = parse_tsv(&tsv);
        assert_eq!(back, vec![
            vec!["普通".to_string(), "含\t制表".into()],
            vec!["多\n行".into(), "含\"引号\"".into()],
            vec!["".into(), "a|b".into()],
        ]);
        let with_head = copy_text(&d, 0..1, &[1], Some(&["b".to_string()]), false, 1 << 20).unwrap();
        assert_eq!(with_head, "b\r\n\"含\t制表\"");
        let md = copy_text(&d, 1..3, &[0, 1], Some(&["a".to_string(), "b".to_string()]), true, 1 << 20).unwrap();
        assert_eq!(md, "| a | b |\n| --- | --- |\n| 多<br>行 | 含\"引号\" |\n|  | a\\|b |");
        assert!(copy_text(&d, 0..3, &[0, 1], None, false, 4).is_err());
        // Excel 复制出来的常见形态
        assert_eq!(parse_tsv("1\t2\r\n3\t4\r\n"), vec![vec!["1", "2"], vec!["3", "4"]]);
        assert_eq!(parse_tsv("单个值"), vec![vec!["单个值"]]);
        assert_eq!(parse_tsv("a\n\nb"), vec![vec!["a"], vec![""], vec!["b"]]);
        assert_eq!(parse_tsv("\"未闭合"), vec![vec!["\"未闭合"]]);
        assert_eq!(parse_tsv("5\"\tx"), vec![vec!["5\"", "x"]]);
    }

    #[test]
    fn selection_stats() {
        let d = mem(vec![vec!["1,200", "x"], vec![" 3.5 ", ""], vec!["-2", "7"]]);
        let st = range_stats(&d, 0..3, &[0, 1]);
        assert_eq!(st.filled, 5);
        assert_eq!(st.numeric, 4);
        assert!((st.sum - 1208.5).abs() < 1e-9);
        assert_eq!((st.min, st.max), (-2.0, 1200.0));
    }

    #[test]
    fn preview_and_detail_helpers() {
        assert_eq!(line_count("one"), 1);
        assert_eq!(line_count("a\nb\nc"), 3);
        assert_eq!(line_count("a\r\nb\r\n"), 3);
        assert_eq!(cell_preview("a\nb", 10), "a ⏎ b");
        assert_eq!(cell_preview("abcdef", 3), "abc…");
        let (t, cut) = detail_text("你好世界", 2);
        assert_eq!(t, "你好");
        assert!(cut);
        let (t, cut) = detail_text("你好", 5);
        assert_eq!(t, "你好");
        assert!(!cut);
    }

    #[test]
    fn tf_macro_switches_language() {
        let n = 3;
        assert_eq!(tf!("{n} 行", "{n} rows"), "3 行");
        assert_eq!(tf!("{} 列", "{} cols", 2), "2 列");
    }

    #[test]
    fn structural_edits_reorder_insert_delete_and_save() {
        let text = "a,b,c\n1,2,3\n4,5,6\n7,8,9\n";
        let p = tmpfile("structural.csv", text.as_bytes());
        let mut d = load_blocking(&p).unwrap();
        // 修改一格，再把行 2 移到最前面，删除列 1，插入新列
        d.set_edit(0, 1, "X".into());
        assert!(d.move_row(2, 0).is_some());
        assert_eq!(d.row_id(0), Some(2));
        assert_eq!(d.row(d.row_id(1).unwrap() as usize), vec!["1", "X", "3"]);
        let StructOp::InsertCols { first: new_col, .. } = d.insert_col(1, "新".into()) else { panic!() };
        assert_eq!(d.n_cols(), 4);
        assert_eq!(d.header(new_col), "新");
        let del = d.delete_col(0).unwrap();
        assert!(matches!(del, StructOp::DeleteCol { at: 0, id: 0 }));
        assert_eq!(d.cols_vec(), vec![new_col, 1, 2]);
        assert_eq!(d.cell(d.row_id(1).unwrap() as usize, 1), "X");
        // 在逻辑行 1 之前插入空行
        let StructOp::InsertRows { first, .. } = d.insert_rows(1, 2) else { panic!() };
        assert_eq!(d.n_rows(), 5);
        assert_eq!(d.row_id(1), Some(first));
        assert!((0..4).all(|c| d.cell(first as usize, c).is_empty()));
        let saved = save_csv(&d).unwrap();
        assert!(saved.structural);
        assert_eq!(saved.headers, vec!["新", "b", "c"]);
        let out = std::fs::read_to_string(&p).unwrap();
        assert_eq!(out, "新,b,c\n,8,9\n,,\n,,\n,X,3\n,5,6\n");
        drop(d);
        let d2 = load_blocking(&p).unwrap();
        assert_eq!(d2.n_rows(), 5);
        assert_eq!(d2.cell(3, 1), "X");
        assert_eq!(d2.headers, vec!["新", "b", "c"]);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn struct_ops_undo_redo_round_trip() {
        let rows: Vec<Vec<&str>> = (0..10).map(|_| vec!["x", "y"]).collect();
        let mut d = mem(rows);
        let orig = d.rows_vec();
        let ops = vec![
            d.insert_rows(3, 2),
            d.delete_rows(&[0, 1, 5, 7, 8]),
            d.move_row(4, 0).unwrap(),
            d.move_row(0, 6).unwrap(),
            d.insert_cols(0, vec!["n".into(), "m".into()]),
            d.move_col(0, 3).unwrap(),
            d.move_col(2, 0).unwrap(),
            d.delete_col(2).unwrap(),
        ];
        let after_rows = d.rows_vec();
        let after_cols = d.cols_vec();
        for op in ops.iter().rev() {
            d.revert_op(op);
        }
        assert_eq!(d.rows_vec(), orig);
        assert_eq!(d.cols_vec(), vec![0, 1]);
        for op in &ops {
            d.apply_op(op);
        }
        assert_eq!(d.rows_vec(), after_rows);
        assert_eq!(d.cols_vec(), after_cols);
    }

    #[test]
    fn undone_structure_saves_as_plain() {
        let text = "a,b\n\"1\",2\n3,4\n";
        let p = tmpfile("undone.csv", text.as_bytes());
        let mut d = load_blocking(&p).unwrap();
        let op = d.move_row(0, 1).unwrap();
        let op2 = d.move_col(0, 1).unwrap();
        d.revert_op(&op2);
        d.revert_op(&op);
        assert!(d.is_structural());
        let saved = save_csv(&d).unwrap();
        assert!(!saved.structural);
        // 普通保存保留原始字节（引号写法不变）
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        drop(d);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn save_as_keeps_original_and_export_writes_selected() {
        let text = "name,age\nalice,30\nbob,25\n";
        let p = tmpfile("saveas_src.csv", text.as_bytes());
        let mut d = load_blocking(&p).unwrap();
        d.set_edit(0, 1, "31".into());
        let target = std::env::temp_dir().join("rustcsv_test").join("saveas_dst.csv");
        let saved = save_csv_as(&d, &target).unwrap();
        assert_eq!(saved.path, target);
        assert_eq!(std::fs::read_to_string(&p).unwrap(), text);
        let out = std::fs::read_to_string(&target).unwrap();
        assert_eq!(out, "name,age\nalice,31\nbob,25\n");
        // 导出：只导出选定行 / 列，带表头
        let exp = std::env::temp_dir().join("rustcsv_test").join("exported.csv");
        let bytes = export_csv(&d, &exp, &[1, 0], &[1]).unwrap();
        assert!(bytes > 0);
        let out = std::fs::read_to_string(&exp).unwrap();
        assert_eq!(out.trim_start_matches('\u{feff}'), "age\n25\n31\n");
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_file(&target);
        let _ = std::fs::remove_file(&exp);
    }

    #[test]
    fn demo_data_is_consistent() {
        let d = demo_data();
        assert_eq!(d.n_rows(), 129_015);
        assert_eq!(d.headers.len(), 7);
        assert_eq!(d.cell(0, 1), "2026-09-08 14:36:42");
    }
}