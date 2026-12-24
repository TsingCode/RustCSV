# -*- coding: utf-8 -*-
"""生成大规模测试 CSV（含中文、带引号字段、含逗号字段）。

用法:
    python gen_test_csv.py [行数] [输出文件]
默认 50000 行，输出 test_data.csv（与脚本同目录）。
"""
import csv
import random
import sys
from pathlib import Path

CITIES = ["北京", "上海", "广州", "深圳", "杭州", "成都", "武汉", "西安", "南京", "重庆"]
PRODUCTS = ["智能手表 Pro", "无线耳机 Air", "机械键盘 K870", "4K 显示器 27寸", "游戏鼠标 G502",
            "USB-C 扩展坞", "降噪头戴耳机", "便携充电宝 2万mAh", "蓝牙音箱 Mini", "电竞椅 人体工学"]
CHANNELS = ["天猫", "京东", "拼多多", "抖音商城", "微信小程序", "线下门店"]
STATUS = ["已完成", "已发货", "待支付", "已退款", "售后中"]


def main() -> None:
    n_rows = int(sys.argv[1]) if len(sys.argv) > 1 else 50_000
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else Path(__file__).parent / "test_data.csv"

    rng = random.Random(42)
    with out.open("w", newline="", encoding="utf-8-sig") as f:  # BOM 方便 Excel 打开
        w = csv.writer(f)
        w.writerow(["订单号", "客户昵称", "城市", "商品名称", "数量", "单价(元)", "总金额(元)",
                    "渠道", "状态", "下单时间", "备注"])
        for i in range(n_rows):
            qty = rng.randint(1, 5)
            price = round(rng.uniform(9.9, 2999.0), 2)
            # 每 500 行放一个带逗号/引号的备注，测试 RFC4180 转义
            if i % 500 == 0:
                note = f'客户要求"加急,次日达",联系人:张三/李四'
            else:
                note = rng.choice(["", "普通快递", "会员赠品已发", "节假日顺延", "发票已开"])
            w.writerow([
                f"SO2026{i:08d}",
                f"用户_{rng.randint(10000, 99999)}",
                rng.choice(CITIES),
                rng.choice(PRODUCTS),
                qty,
                f"{price:.2f}",
                f"{qty * price:.2f}",
                rng.choice(CHANNELS),
                rng.choice(STATUS),
                f"2026-{rng.randint(1, 12):02d}-{rng.randint(1, 28):02d} "
                f"{rng.randint(0, 23):02d}:{rng.randint(0, 59):02d}",
                note,
            ])
    size_mb = out.stat().st_size / 1048576
    print(f"OK: {out}  {n_rows} rows, {size_mb:.1f} MB")


if __name__ == "__main__":
    main()
