//! 每个标签页对应的文档状态：视图顺序、筛选/排序、列宽/隐藏列、撤销/重做、结构编辑。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use crate::data::{CsvData, Edits, Layout, Saved, Source, StructOp};

/// 一次单元格修改（按行 id / 列 id 记录，行或列移动后仍然指向同一个单元格）。
#[derive(Clone, Debug)]
pub struct Edit {
    pub raw_row: usize,
    pub col: usize,
    pub old: String,
    pub new: String,
}

/// 撤销栈中的一步：单元格修改或结构修改（行 / 列 的插入、删除、移动）。
/// 结构修改只记录操作本身，不保存整份行顺序快照（几千万行时每份快照上百 MB）。
#[derive(Clone)]
pub enum Step {
    Cells(Vec<Edit>),
    Structure(StructOp),
}

#[derive(Clone, Default)]
pub struct ViewOptions {
    pub query: String,
    pub filter_col: Option<usize>,
    pub filter_text: String,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
}

/// 可见行顺序（逻辑行号）。未筛选未排序时不存数组（几亿行也只占一个整数）。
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

    /// 显示行号 → 逻辑行号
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
    /// 可见行的逻辑行号（按显示顺序）。
    pub order: Order,
    pub query: String,
    pub filter_col: Option<usize>,
    pub filter_text: String,
    pub sort_col: Option<usize>,
    pub sort_desc: bool,
    /// 隐藏的列（列 id）
    pub hidden: HashSet<u32>,
    /// 隐藏的行（行 id，只影响显示，不写入文件）
    pub hidden_rows: HashSet<u32>,
    /// 用户手动调整过的列宽（像素，未缩放），按列 id。
    pub widths: HashMap<u32, f32>,
    /// 撤销栈
    pub history: Vec<Step>,
    pub cursor: usize,
    pub saved: usize,
    pub save_ms: Option<u128>,
    pub save_err: Option<String>,
    pub revision: u64,
    /// 从映射区解析出的行（按行 id 缓存）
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
            hidden_rows: HashSet::new(),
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

    /// 全部列 id（按显示顺序）。
    pub fn all_cols(&self) -> Vec<usize> {
        self.data.cols_vec().into_iter().map(|c| c as usize).collect()
    }

    /// 可见列 id（按显示顺序）。
    pub fn visible_cols(&self) -> Vec<usize> {
        self.data.cols_vec().into_iter().filter(|c| !self.hidden.contains(c)).map(|c| c as usize).collect()
    }

    /// 列 id → 显示位置（按全部列计）。
    pub fn col_pos(&self, col: usize) -> usize {
        self.data.col_pos(col as u32).unwrap_or(0)
    }

    pub fn label(&self, col: usize) -> String {
        let h = self.data.header(col as u32);
        if !h.is_empty() {
            h
        } else {
            format!("列 {}", address(self.col_pos(col)))
        }
    }

    /// 逻辑行号 → 行 id
    pub fn row_id(&self, logical: usize) -> Option<u32> {
        self.data.row_id(logical)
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

    /// 有筛选 / 排序 / 隐藏行之一时，显示顺序不等于自然顺序。
    pub fn is_view_modified(&self) -> bool {
        self.is_filtered() || self.is_sorted() || !self.hidden_rows.is_empty()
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

    /// 修改过的单元格（行 id, 列 id），用于高亮。
    pub fn edited_cells(&self) -> HashSet<(usize, usize)> {
        self.data.edits.iter().flat_map(|(r, m)| m.keys().map(move |c| (*r as usize, *c as usize))).collect()
    }

    /// 修改摘要：(修改过的单元格数, 结构操作步数)
    pub fn change_summary(&self) -> (usize, usize) {
        let cells = self.data.edits.values().map(|m| m.len()).sum();
        let structural = self.history[..self.cursor].iter().filter(|s| matches!(s, Step::Structure(_))).count();
        (cells, structural)
    }

    pub fn apply_view(&mut self, order: Option<Vec<u32>>) {
        let base = match order {
            Some(v) => Order::Rows(v),
            None => Order::All(self.data.n_rows()),
        };
        self.order = self.filter_hidden(base);
    }

    /// 从显示顺序中去掉隐藏行。
    fn filter_hidden(&self, order: Order) -> Order {
        if self.hidden_rows.is_empty() {
            return order;
        }
        let visible = |li: usize| self.data.row_id(li).map(|id| !self.hidden_rows.contains(&id)).unwrap_or(false);
        match order {
            Order::All(n) => Order::Rows((0..n).filter(|&i| visible(i)).map(|i| i as u32).collect()),
            Order::Rows(v) => Order::Rows(v.into_iter().filter(|&i| visible(i as usize)).collect()),
        }
    }

    /// 未筛选未排序时的自然顺序（跳过隐藏行）。
    pub fn plain_order(&self) -> Order {
        self.filter_hidden(Order::All(self.data.n_rows()))
    }

    /// 隐藏若干行（行 id）：立即从当前视图中移除，不写入文件。
    pub fn hide_rows(&mut self, ids: &[u32]) {
        for &id in ids {
            self.hidden_rows.insert(id);
        }
        let o = self.order.clone();
        self.order = self.filter_hidden(o);
    }

    /// 取消隐藏全部行，返回是否真的取消了。
    pub fn unhide_rows(&mut self) -> bool {
        if self.hidden_rows.is_empty() {
            return false;
        }
        self.hidden_rows.clear();
        true
    }

    /// 流式加载追加了行：未筛选时直接扩展恒等顺序。
    pub fn rows_appended(&mut self) {
        if let Order::All(_) = self.order {
            self.order = self.plain_order();
        }
    }

    /// 取一行（逻辑行号，带缓存）。
    pub fn row(&self, logical: usize) -> Rc<Vec<String>> {
        let Some(id) = self.row_id(logical) else {
            return Rc::new(Vec::new());
        };
        let key = id as usize;
        if let Some(r) = self.rows.borrow().get(&key) {
            return r.clone();
        }
        let r = Rc::new(self.data.row(key));
        let mut cache = self.rows.borrow_mut();
        if cache.len() >= ROW_CACHE {
            cache.clear();
        }
        cache.insert(key, r.clone());
        r
    }

    fn forget(&self, row_id: usize) {
        self.rows.borrow_mut().remove(&row_id);
    }

    pub fn cell(&self, display_row: usize, col: usize) -> String {
        match self.order.get(display_row) {
            Some(li) => self.raw_cell(li, col),
            None => String::new(),
        }
    }

    /// 按逻辑行号取单元格。
    pub fn raw_cell(&self, logical: usize, col: usize) -> String {
        match self.row_id(logical) {
            Some(id) => self.data.cell(id as usize, col),
            None => String::new(),
        }
    }

    pub fn set_cell(&mut self, logical: usize, col: usize, value: String) -> bool {
        self.set_cells(vec![(logical, col, value)]) > 0
    }

    /// 批量修改（作为一步撤销），按逻辑行号与列 id。返回实际改变的单元格数。
    pub fn set_cells(&mut self, cells: Vec<(usize, usize, String)>) -> usize {
        let mut step = Vec::new();
        for (logical, col, value) in cells {
            let Some(id) = self.data.row_id(logical) else { continue };
            let id = id as usize;
            let old = self.data.cell(id, col);
            if old == value {
                continue;
            }
            Arc::make_mut(&mut self.data).set_edit(id, col, value.clone());
            self.forget(id);
            step.push(Edit { raw_row: id, col, old, new: value });
        }
        let n = step.len();
        if n > 0 {
            // 编辑后丢弃重做分支
            self.history.truncate(self.cursor);
            self.history.push(Step::Cells(step));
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
        match self.history[self.cursor].clone() {
            Step::Cells(step) => {
                for e in step.into_iter().rev() {
                    Arc::make_mut(&mut self.data).set_edit(e.raw_row, e.col, e.old);
                    self.forget(e.raw_row);
                }
            }
            Step::Structure(op) => {
                Arc::make_mut(&mut self.data).revert_op(&op);
                self.after_structure();
            }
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
        match step {
            Step::Cells(step) => {
                for e in step {
                    Arc::make_mut(&mut self.data).set_edit(e.raw_row, e.col, e.new);
                    self.forget(e.raw_row);
                }
            }
            Step::Structure(op) => {
                Arc::make_mut(&mut self.data).apply_op(&op);
                self.after_structure();
            }
        }
        self.revision += 1;
        true
    }

    /// 撤销 / 重做结构修改后：清行缓存、修正视图顺序（筛选 / 排序由界面随后重算）。
    fn after_structure(&mut self) {
        self.rows.borrow_mut().clear();
        // 视图顺序按新的行数修正
        match &mut self.order {
            Order::All(n) => *n = self.data.n_rows(),
            Order::Rows(v) => {
                let n = self.data.n_rows();
                v.retain(|i| (*i as usize) < n);
            }
        }
        if !self.is_view_modified() {
            self.order = Order::All(self.data.n_rows());
        }
    }

    // ---- 结构编辑（一步撤销） ----

    fn push_structure(&mut self, op: StructOp) {
        self.history.truncate(self.cursor);
        self.history.push(Step::Structure(op));
        self.cursor = self.history.len();
        self.revision += 1;
    }

    /// 在第 at 个逻辑行之前插入 n 个空行，返回插入后第一行的逻辑行号。
    pub fn insert_rows(&mut self, at: usize, n: usize) -> usize {
        if n == 0 {
            return at;
        }
        let op = Arc::make_mut(&mut self.data).insert_rows(at, n);
        self.push_structure(op);
        let at = at.min(self.data.n_rows());
        self.shift_order_after_insert(at, n);
        at
    }

    fn shift_order_after_insert(&mut self, at: usize, n: usize) {
        match &mut self.order {
            Order::All(len) => *len = self.data.n_rows(),
            Order::Rows(v) => {
                for i in v.iter_mut() {
                    if (*i as usize) >= at {
                        *i += n as u32;
                    }
                }
            }
        }
    }

    /// 删除若干逻辑行（一步撤销）。
    pub fn delete_rows(&mut self, logical: &[usize]) -> usize {
        let n = self.data.n_rows();
        let mut ix: Vec<usize> = logical.iter().copied().filter(|&i| i < n).collect();
        ix.sort_unstable();
        ix.dedup();
        if ix.is_empty() {
            return 0;
        }
        let op = Arc::make_mut(&mut self.data).delete_rows(&ix);
        self.push_structure(op);
        self.rows.borrow_mut().clear();
        // 同步视图顺序：删除对应显示位置，后面的显示位置前移
        match &mut self.order {
            Order::All(len) => *len = self.data.n_rows(),
            Order::Rows(v) => {
                let set: HashSet<u32> = ix.iter().map(|&i| i as u32).collect();
                v.retain(|x| !set.contains(x));
                for x in v.iter_mut() {
                    let shift = ix.partition_point(|&d| d < *x as usize);
                    *x -= shift as u32;
                }
            }
        }
        ix.len()
    }

    /// 按显示位置移动行：把第 d_from 个显示行插到第 g 个显示行之前（g = 显示行数表示放到最后）。
    /// 有筛选 / 搜索 / 隐藏行时同样可用：按目标位置的邻居换算成文件中的位置。返回移动后的显示行号。
    pub fn move_row_display(&mut self, d_from: usize, g: usize) -> Option<usize> {
        let n = self.order.len();
        if d_from >= n {
            return None;
        }
        let g = g.min(n);
        if g == d_from || g == d_from + 1 {
            return None;
        }
        let l_from = self.order.get(d_from)?;
        let l_target = if g < n { self.order.get(g)? } else { self.order.get(n - 1)? + 1 };
        let to = if l_target > l_from { l_target - 1 } else { l_target };
        let op = Arc::make_mut(&mut self.data).move_row(l_from, to)?;
        self.push_structure(op);
        self.rows.borrow_mut().clear();
        let d_to = if g > d_from { g - 1 } else { g };
        // 显示顺序里存的是逻辑行号：移动后区间内的行号整体平移一位
        if let Order::Rows(v) = &mut self.order {
            for x in v.iter_mut() {
                let xi = *x as usize;
                let ni = if xi == l_from {
                    to
                } else if l_from < to && xi > l_from && xi <= to {
                    xi - 1
                } else if to < l_from && xi >= to && xi < l_from {
                    xi + 1
                } else {
                    xi
                };
                *x = ni as u32;
            }
            let id = v.remove(d_from);
            v.insert(d_to, id);
        }
        Some(d_to)
    }

    /// 在逻辑列位置 at 之前插入多列（一步撤销），返回第一个新列 id。
    pub fn insert_cols(&mut self, at: usize, headers: Vec<String>) -> usize {
        let op = Arc::make_mut(&mut self.data).insert_cols(at, headers);
        let id = match op {
            StructOp::InsertCols { first, .. } => first as usize,
            _ => 0,
        };
        self.push_structure(op);
        self.rows.borrow_mut().clear();
        id
    }

    /// 把第 from 列移动到第 to 列（按全部列计，一步撤销）。
    pub fn move_col(&mut self, from: usize, to: usize) -> bool {
        let Some(op) = Arc::make_mut(&mut self.data).move_col(from, to) else {
            return false;
        };
        self.push_structure(op);
        self.rows.borrow_mut().clear();
        true
    }

    /// 删除列 id（至少保留一列）。返回是否成功。
    pub fn delete_col(&mut self, col: usize) -> bool {
        let Some(pos) = self.data.col_pos(col as u32) else {
            return false;
        };
        let Some(op) = Arc::make_mut(&mut self.data).delete_col(pos) else {
            return false;
        };
        self.push_structure(op);
        self.rows.borrow_mut().clear();
        self.hidden.remove(&(col as u32));
        self.widths.remove(&(col as u32));
        if self.sort_col == Some(col) {
            self.sort_col = None;
        }
        if self.filter_col == Some(col) {
            self.filter_col = None;
            self.filter_text.clear();
        }
        true
    }

    /// 隐藏列（至少保留一列可见）。返回是否隐藏成功。
    pub fn hide_col(&mut self, col: usize) -> bool {
        if self.visible_cols().len() <= 1 || self.data.col_pos(col as u32).is_none() {
            return false;
        }
        self.hidden.insert(col as u32)
    }

    pub fn is_col_hidden(&self, col: usize) -> bool {
        self.hidden.contains(&(col as u32))
    }

    /// 保存成功：切换到新文件的映射。
    /// - 普通保存：保留保存期间新产生的修改（与快照不同的覆盖项），光标位置不变。
    /// - 结构保存：新文件已按当前布局重写，重建覆盖层（只保留保存期间的新修改）、清空撤销历史。
    pub fn apply_saved(&mut self, saved: Saved, snapshot: &Edits, cursor_at_save: usize) {
        // 结构保存后列 id 重新编号：按新列顺序把当前列宽（含手动调整过的）带过去
        let new_widths: Option<Vec<f32>> =
            saved.structural.then(|| saved.col_ids.iter().map(|&c| self.base_width(c as usize)).collect());
        let d = Arc::make_mut(&mut self.data);
        d.source = Source::Map { map: saved.map, index: saved.index };
        d.file_len = saved.file_len;
        d.headers = saved.headers;
        d.n_cols = saved.n_cols;
        if saved.structural {
            d.layout = Layout::default();
        } else {
            // 普通保存：文件顺序未变。清掉顺序表，但保留新增行列的编号与列名，撤销 / 重做历史继续可用
            d.layout.rows = None;
            d.layout.cols = None;
        }
        if let Some(w) = new_widths {
            d.col_widths = w;
        }
        if saved.structural {
            // 旧 id → 新 id 的映射
            let mut row_map: HashMap<u32, u32> = HashMap::new();
            for (new_i, id) in saved.row_ids.iter().enumerate() {
                row_map.insert(*id, new_i as u32);
            }
            let mut col_map: HashMap<u32, u32> = HashMap::new();
            for (new_i, id) in saved.col_ids.iter().enumerate() {
                col_map.insert(*id, new_i as u32);
            }
            let mut keep = Edits::new();
            for (row, cols) in &d.edits {
                for (col, v) in cols {
                    if snapshot.get(row).and_then(|c| c.get(col)) == Some(v) {
                        continue;
                    }
                    if let (Some(&nr), Some(&nc)) = (row_map.get(row), col_map.get(col)) {
                        keep.entry(nr).or_default().insert(nc, v.clone());
                    }
                }
            }
            d.edits = keep;
            self.history.clear();
            self.cursor = 0;
            self.saved = 0;
            self.hidden.clear();
            self.widths.clear();
            self.hidden_rows.clear();
            self.sort_col = None;
            self.filter_col = None;
            self.filter_text.clear();
            self.order = Order::All(d.n_rows());
        } else {
            let mut keep = Edits::new();
            for (row, cols) in &d.edits {
                for (col, v) in cols {
                    if snapshot.get(row).and_then(|c| c.get(col)) != Some(v) {
                        keep.entry(*row).or_default().insert(*col, v.clone());
                    }
                }
            }
            d.edits = keep;
            self.saved = cursor_at_save;
        }
        self.rows.borrow_mut().clear();
        self.save_err = None;
    }

    /// 列基础宽度（未缩放），按列 id。
    pub fn base_width(&self, col: usize) -> f32 {
        if let Some(w) = self.widths.get(&(col as u32)) {
            return *w;
        }
        self.data.col_widths.get(col).copied().unwrap_or(150.0).max(95.0)
    }

    pub fn set_width(&mut self, col: usize, w: f32) {
        self.widths.insert(col as u32, w);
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