#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
/// 数据层在独立的 rustcsv-core 包中（单独按性能优化），这里沿用 crate::data 路径
use rustcsv_core as data;
mod document;
mod icons;
mod input;
mod settings;
mod theme;

fn main() {
    app::run();
}