//! 每个标签页对应的文档状态：视图顺序、筛选/排序、列宽/隐藏列、撤销/重做。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::data::{CsvData, Edits, Saved, Source};

#[derive(Clone, Debug)]
pub struct Edit {
    pub raw_row: usize,
    pub col: usize,
    pub old: String,
    pub new: String,
}

#[derive(Clone, Default)]
pub struct ViewOptions {
    pub query: String,
    pub filter_col: Option<usize>,
    pub filter_text: String,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
}

/// 可见行顺序。未筛选未排序时不存数组（几亿行也只占一个整数）。
#[derive(Clone)]
pub enum Order {
    All(usize),
    Rows(Vec<u32>),
}

impl Order {
    pub fn len(&self) -> usize {
        match self {
            Order::All(n) => *n,
            Order::Rows(v) => v.len(),
        }
    }

    /// 显示行号 → 原始行号
    pub fn get(&self, i: usize) -> Option<usize> {
        match self {
            Order::All(n) => (i < *n).then_some(i),
            Order::Rows(v) => v.get(i).map(|r| *r as usize),
        }
    }
}

/// 最近访问的行缓存条数（虚拟滚动每帧只渲染几十行）。
const ROW_CACHE: usize = 1024;

pub struct Document {
    pub data: Arc<CsvData>,
    /// 可见行的原始行号（按显示顺序）。
    pub order: Order,
    pub query: String,
    pub filter_col: Option<usize>,
    pub filter_text: String,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
    pub hidden: HashSet<usize>,
    /// 用户手动调整过的列宽（像素，未缩放）。
    pub widths: HashMap<usize, f32>,
    /// 撤销栈：每一步可包含多个单元格（粘贴 / 批量清空算一步）
    pub history: Vec<Vec<Edit>>,
    pub cursor: usize,
    pub saved: usize,
    pub save_ms: Option<u128>,
    pub save_err: Option<String>,
    pub revision: u64,
    /// 从映射区解析出的行（按原始行号缓存）
    rows: RefCell<HashMap<usize, Rc<Vec<String>>>>,
}

impl Document {
    pub fn new(data: Arc<CsvData>) -> Self {
        let order = Order::All(data.n_rows());
        Self {
            data,
            order,
            query: String::new(),
            filter_col: None,
            filter_text: String::new(),
            sort_col: None,
            sort_desc: false,
            hidden: HashSet::new(),
            widths: Default::default(),
            history: Vec::new(),
            cursor: 0,
            saved: 0,
            save_ms: None,
            save_err: None,
            revision: 0,
            rows: RefCell::new(HashMap::new()),
        }
    }

    pub fn n_cols(&self) -> usize {
        self.data.n_cols()
    }

    pub fn visible_cols(&self) -> Vec<usize> {
        (0..self.n_cols()).filter(|c| !self.hidden.contains(c)).collect()
    }

    pub fn label(&self, col: usize) -> String {
        match self.data.headers.get(col) {
            Some(h) if !h.is_empty() => h.clone(),
            _ => format!("列 {}", address(col)),
        }
    }

    pub fn total_rows(&self) -> usize {
        self.data.n_rows()
    }

    pub fn is_filtered(&self) -> bool {
        !self.query.trim().is_empty() || !self.filter_text.trim().is_empty()
    }

    pub fn is_sorted(&self) -> bool {
        self.sort_col.is_some()
    }

    pub fn is_dirty(&self) -> bool {
        self.cursor != self.saved
    }

    pub fn can_undo(&self) -> bool {
        self.cursor > 0
    }

    pub fn can_redo(&self) -> bool {
        self.cursor < self.history.len()
    }

    pub fn options(&self) -> ViewOptions {
        ViewOptions {
            query: self.query.clone(),
            filter_col: self.filter_col,
            filter_text: self.filter_text.clone(),
            sort_col: self.sort_col,
            sort_desc: self.sort_desc,
        }
    }

    /// 修改后的行若曾经被编辑过则高亮显示。
    pub fn edited_cells(&self) -> HashSet<(usize, usize)> {
        self.history[..self.cursor].iter().flatten().map(|e| (e.raw_row, e.col)).collect()
    }

    pub fn apply_view(&mut self, order: Option<Vec<u32>>) {
        self.order = match order {
            Some(v) => Order::Rows(v),
            None => Order::All(self.data.n_rows()),
        };
    }

    /// 流式加载追加了行：未筛选时直接扩展恒等顺序。
    pub fn rows_appended(&mut self) {
        if let Order::All(_) = self.order {
            self.order = Order::All(self.data.n_rows());
        }
    }

    /// 取一行（带缓存）。
    pub fn row(&self, raw: usize) -> Rc<Vec<String>> {
        if let Some(r) = self.rows.borrow().get(&raw) {
            return r.clone();
        }
        let r = Rc::new(self.data.row(raw));
        let mut cache = self.rows.borrow_mut();
        if cache.len() >= ROW_CACHE {
            cache.clear();
        }
        cache.insert(raw, r.clone());
        r
    }

    fn forget(&self, raw: usize) {
        self.rows.borrow_mut().remove(&raw);
    }

    pub fn cell(&self, display_row: usize, col: usize) -> String {
        match self.order.get(display_row) {
            Some(raw) => self.raw_cell(raw, col),
            None => String::new(),
        }
    }

    pub fn raw_cell(&self, raw: usize, col: usize) -> String {
        self.row(raw).get(col).cloned().unwrap_or_default()
    }

    pub fn set_cell(&mut self, raw_row: usize, col: usize, value: String) -> bool {
        self.set_cells(vec![(raw_row, col, value)]) > 0
    }

    /// 批量修改（作为一步撤销）。返回实际改变的单元格数。
    pub fn set_cells(&mut self, cells: Vec<(usize, usize, String)>) -> usize {
        let mut step = Vec::new();
        for (raw_row, col, value) in cells {
            let old = self.raw_cell(raw_row, col);
            if old == value {
                continue;
            }
            self.write_raw(raw_row, col, value.clone());
            step.push(Edit { raw_row, col, old, new: value });
        }
        let n = step.len();
        if n > 0 {
            // 编辑后丢弃重做分支
            self.history.truncate(self.cursor);
            self.history.push(step);
            self.cursor = self.history.len();
            self.revision += 1;
        }
        n
    }

    pub fn undo(&mut self) -> bool {
        if self.cursor == 0 {
            return false;
        }
        self.cursor -= 1;
        let step = self.history[self.cursor].clone();
        for e in step.into_iter().rev() {
            self.write_raw(e.raw_row, e.col, e.old);
        }
        self.revision += 1;
        true
    }

    pub fn redo(&mut self) -> bool {
        if self.cursor >= self.history.len() {
            return false;
        }
        let step = self.history[self.cursor].clone();
        self.cursor += 1;
        for e in step {
            self.write_raw(e.raw_row, e.col, e.new);
        }
        self.revision += 1;
        true
    }

    fn write_raw(&mut self, raw_row: usize, col: usize, value: String) {
        Arc::make_mut(&mut self.data).set_edit(raw_row, col, value);
        self.forget(raw_row);
    }

    /// 保存成功：切换到新文件的映射。保存期间新产生的修改（与快照不同的覆盖项）继续保留。
    pub fn apply_saved(&mut self, saved: Saved, snapshot: &Edits, cursor_at_save: usize) {
        let d = Arc::make_mut(&mut self.data);
        d.source = Source::Map { map: saved.map, index: saved.index };
        d.file_len = saved.file_len;
        let mut keep = Edits::new();
        for (row, cols) in &d.edits {
            for (col, v) in cols {
                if snapshot.get(row).and_then(|c| c.get(col)) != Some(v) {
                    keep.entry(*row).or_default().insert(*col, v.clone());
                }
            }
        }
        d.edits = keep;
        self.rows.borrow_mut().clear();
        self.saved = cursor_at_save;
        self.save_err = None;
    }

    /// 列基础宽度（未缩放）。
    pub fn base_width(&self, col: usize) -> f32 {
        if let Some(w) = self.widths.get(&col) {
            return *w;
        }
        self.data.col_widths.get(col).copied().unwrap_or(150.0).max(95.0)
    }
}

/// Excel 风格列名：0 -> A, 25 -> Z, 26 -> AA。
pub fn address(c: usize) -> String {
    let mut n = c as i64;
    let mut s = String::new();
    loop {
        s.insert(0, (b'A' + (n % 26) as u8) as char);
        if n < 26 {
            break;
        }
        n = n / 26 - 1;
    }
    s
}