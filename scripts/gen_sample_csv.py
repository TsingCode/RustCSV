"""生成 RustCSV 对比测试用的「大单元格」CSV 样例（全部为虚构数据）。

结构仿照常见的业务日志导出：7 列，约 50 万行 / 5GB，每行约 10KB：
    event_time   2026-01-01 00:00:00 起递增的时间
    user_id      16–20 位数字 ID
    page_title   简短中文标题（虚构的「示例商城」页面 / 商品名）
    payload      JSON 长文本：中位数约 4 千字符、最长约 4.5 万字符；约 2% 为带换行的格式化 JSON（多行单元格）
    is_success   true / false
    request_id   32 位十六进制
    trace_id     40–48 位字母数字

输出是确定的：同样的 --rows 与 --seed 在任何电脑上生成的文件逐字节相同，可用 SHA-256 核对。

用法：
    python scripts/gen_sample_csv.py                         # 默认 50 万行（约 5GB）→ rustcsv_sample_5GB.csv
    python scripts/gen_sample_csv.py --rows 100000 -o 1GB.csv  # 约 1GB
"""
import argparse, hashlib, json, math, os, random, sys, time
from multiprocessing import Pool

CHUNK = 5000

CITIES = ["北京", "上海", "广州", "深圳", "杭州", "成都", "武汉", "西安", "南京", "重庆", "苏州", "长沙", "厦门", "青岛", "昆明"]
PAGES = ["首页", "搜索结果", "购物车", "结算页", "订单详情", "我的收藏", "优惠券中心", "会员中心", "客服对话", "商品详情", "限时特卖", "新品上架", "物流跟踪", "评价晒单", "售后申请"]
GOODS = ["陶瓷马克杯", "无线蓝牙耳机", "保温饭盒", "纯棉T恤", "机械键盘", "折叠雨伞", "帆布双肩包", "护眼台灯", "空气炸锅", "不锈钢水壶",
         "运动跑鞋", "羊毛围巾", "蓝牙音箱", "电动牙刷", "瑜伽垫", "收纳盒", "手冲咖啡壶", "多肉盆栽", "儿童绘本", "钢笔礼盒",
         "竹制砧板", "折叠露营椅", "智能体重秤", "香薰蜡烛", "降噪睡眠眼罩", "便携充电宝", "复古胶片相机", "拼图玩具", "绿茶礼盒", "手工香皂"]
TAGS = ["家居", "厨房", "数码", "服饰", "运动", "户外", "母婴", "图书", "美妆", "食品", "办公", "礼品"]
PHRASES = ["包装完好，物流很快", "颜色和图片一致", "尺寸比预期略大", "做工细致，手感不错", "已经是第二次购买了", "送给朋友当生日礼物",
           "希望下次能有更多颜色可选", "客服回复及时，问题已解决", "性价比很高，推荐购买", "说明书写得很清楚", "周末去公园试用了一下",
           "和家人一起用，大家都很满意", "快递员送货上门，服务热情", "价格比实体店便宜一些", "使用一周后再来追评", "外观简洁，适合办公室",
           "清洗起来比较方便", "比上一代产品轻了不少", "参加活动时用优惠券买的", "雨天出门也没问题"]

def text(rng, n):
    """由短语拼成的一段中文，约 n 个字"""
    out, total = [], 0
    while total < n:
        p = rng.choice(PHRASES); out.append(p); total += len(p) + 1
    return "，".join(out) + "。"

def item(rng, seq, day):
    g = rng.choice(GOODS)
    return {
        "seq": seq,
        "sku": f"SKU-{rng.randrange(10000, 99999)}",
        "name": g,
        "qty": rng.randint(1, 5),
        "price": f"{rng.randrange(500, 99900) / 100:.2f}",
        "tags": rng.sample(TAGS, 2),
        "added_at": f"{day}T{rng.randrange(24):02d}:{rng.randrange(60):02d}:{rng.randrange(60):02d}+08:00",
        "review": text(rng, rng.randint(10, 60)) if rng.random() < 0.35 else "",
    }

def payload(rng, target, day, uid):
    doc = {
        "schema": "demo.order.v2",
        "store": "示例商城",
        "user": {"id": uid, "level": rng.choice(["普通", "白银", "黄金", "钻石"]), "city": rng.choice(CITIES)},
        "device": {"os": rng.choice(["Android 15", "iOS 19", "HarmonyOS 6", "Windows 11", "macOS 26"]), "app": f"5.{rng.randrange(20)}.{rng.randrange(10)}"},
        "remark": text(rng, rng.randint(20, 120)),
        "items": [],
    }
    s = json.dumps(doc, ensure_ascii=False, separators=(",", ":"))
    seq = 0
    while len(s) < target:
        seq += 1
        doc["items"].append(item(rng, seq, day))
        if seq % 4 == 0 or len(s) + 260 >= target:
            s = json.dumps(doc, ensure_ascii=False, separators=(",", ":"))
    if target < 20000 and rng.random() < 0.02:   # 少量格式化 JSON：单元格内含换行
        s = json.dumps(doc, ensure_ascii=False, indent=2)
    return s

def q(v):
    return '"' + v.replace('"', '""') + '"' if ('"' in v or "," in v or "\n" in v) else v

def chunk(args):
    seed, k, n_rows = args
    rng = random.Random(f"{seed}-{k}")
    start = 1767196800  # 2026-01-01 00:00:00 UTC+8 起
    lines = []
    for i in range(k * CHUNK, min((k + 1) * CHUNK, n_rows)):
        t = start + i * 15 + rng.randrange(15)
        tm = time.gmtime(t + 8 * 3600)
        day = time.strftime("%Y-%m-%d", tm)
        digits = rng.randint(16, 20)
        uid = str(rng.randrange(10 ** (digits - 1), 10 ** digits))
        # 对数正态：中位数约 4000 字符，长尾截断在 45000
        target = int(min(45000, max(120, math.exp(rng.gauss(8.3, 1.08)))))
        page = rng.choice(PAGES)
        title = page if rng.random() < 0.4 else f"{page} · {rng.choice(GOODS)}"
        row = [
            time.strftime("%Y-%m-%d %H:%M:%S", tm),
            uid,
            title,
            payload(rng, target, day, uid),
            "true" if rng.random() < 0.93 else "false",
            "%032x" % rng.getrandbits(128),
            "".join(rng.choice("0123456789abcdefghijklmnopqrstuvwxyz") for _ in range(rng.choice((40, 40, 40, 44, 48)))),
        ]
        lines.append(",".join(q(v) for v in row))
    return ("\n".join(lines) + "\n").encode("utf-8")

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rows", type=int, default=500_000)
    ap.add_argument("--seed", default="rustcsv")
    ap.add_argument("-o", "--out", default="rustcsv_sample_5GB.csv")
    a = ap.parse_args()
    n_chunks = math.ceil(a.rows / CHUNK)
    h = hashlib.sha256(); size = 0; t0 = time.time()
    with open(a.out, "wb") as f, Pool() as pool:
        head = "\ufeffevent_time,user_id,page_title,payload,is_success,request_id,trace_id\n".encode("utf-8")
        f.write(head); h.update(head); size += len(head)
        for k, b in enumerate(pool.imap(chunk, [(a.seed, k, a.rows) for k in range(n_chunks)], chunksize=1)):
            f.write(b); h.update(b); size += len(b)
            if k % 10 == 0 or k == n_chunks - 1:
                print(f"\r{min((k + 1) * CHUNK, a.rows):,} / {a.rows:,} 行  {size / 2**30:.2f} GB  {time.time() - t0:.0f}s", end="", flush=True)
    print(f"\n{a.out}: {a.rows:,} 行, {size:,} 字节 ({size / 2**30:.2f} GB)\nSHA-256: {h.hexdigest()}")

if __name__ == "__main__":
    main()