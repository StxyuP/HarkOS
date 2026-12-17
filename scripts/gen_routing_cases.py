"""Generate ~1000 diverse dev routing cases (unique utterances, varied length/shape).

Flavours: plain, short, long, roundabout, weird, multi (two asks in one breath).
The hand-written core set (tests/routing/cases.jsonl) stays the tuning set;
this generated file is the wide net for measuring robustness.
"""
from __future__ import annotations

import json
import random
from pathlib import Path

ROOT = Path("C:/Users/gugmn/Workspace/hark")
OUT = ROOT / "tests" / "routing" / "cases_dev1000.jsonl"
SEED = 20261217
TARGET = 1000

FILES = ["README.md", "config.json", "report.pdf", "notes.txt", "main.py", "package.json",
         "todo.md", "budget.xlsx", "invoice_2026.pdf", "app.log", "settings.yaml", "index.html"]
FOLDERS = ["reports", "src", "docs", "logs", "scripts", "assets", "data", "tests"]
APPS = ["Chrome", "VS Code", "Notepad", "Calculator", "Excel", "Spotify", "Telegram", "Word",
        "File Explorer", "PowerShell", "Brave", "Edge"]
WORDS = ["session", "timeout", "mission", "router", "callback", "migrate", "token", "cache"]
PATTERNS = ["report", "invoice", "config", "test_", "*.md", "package"]
URLS = ["example.com", "google.com", "github.com", "wikipedia.org", "youtube.com"]
QUERIES = ["ราคาทอง", "ข่าว AI", "ราคา RTX 5090", "อากาศกรุงเทพ", "หุ้นไทยวันนี้"]
MINUTES = [3, 5, 10, 15, 20, 30, 45, 60]
KEYS = ["Ctrl+S", "Ctrl+C", "Alt+Tab", "Win+D", "Ctrl+Shift+T", "Ctrl+Z"]
PROCS = ["pytest", "npm run build", "git status", "docker ps", "npm test", "cargo test"]
TEXTS = ["hello world", "ขอบคุณครับ", "meeting at 3pm", "test 123"]
LABELS = ["ปุ่มบันทึก", "ปุ่มตกลง", "ปุ่มยกเลิก", "ช่องค้นหา", "ปุ่มส่ง"]
TOPICS = ["การย้ายไป Rust", "งานเมื่อวาน", "การประชุม", "โปรเจกต์ hark"]
FACTS = ["ฉันชอบตอบสั้นๆ", "ฉันทำงานจากบ้านทุกวันศุกร์", "ฉันเกลียด mock test", "ฉันดื่มกาแฟทุกเช้า"]
SPOKEN = ["ทรูมูฟ", "วันนา", "กะทิ", "ซีพีออลล์"]
CANON = ["TrueMove", "Wanna", "Kathii", "CP All"]
SETTINGS = ["turn_detection", "screen_look", "ui_language", "theme"]
SETTING_VALS = ["snappy", "true", "en", "dark"]

# (tool, action, templates, required_slots)
INTENTS: list[tuple[str, str | None, list[str]]] = [
    ("ask_web", None, ["หา {query} ล่าสุดหน่อย", "ค้นเว็บเรื่อง {query} ให้ที", "ข่าว {query} วันนี้มีอะไรบ้าง",
                       "{query} ราคาเท่าไหร่ตอนนี้", "ช่วยสรุป {url} ให้หน่อย", "เปิดดู {url} แล้วบอกว่ามีอะไร"]),
    ("read_aloud", "start", ["อ่าน {file} ให้ฟังหน่อย", "อ่านไฟล์ {file} ให้ฟัง", "ช่วยอ่านออกเสียง {file}",
                             "อ่าน {url} ให้ฟังที"]),
    ("read_aloud", "stop", ["หยุดอ่านก่อน", "พอแล้ว หยุดอ่าน", "ไม่ต้องอ่านต่อ"]),
    ("read_aloud", "next", ["อ่านอันต่อไป", "ไปบทต่อไป", "ข้ามไปตอนหน้า"]),
    ("read_aloud", "previous", ["ย้อนกลับไปตอนก่อนหน้า", "อ่านอันที่แล้ว"]),
    ("read_aloud", "status", ["ตอนนี้กำลังอ่านอะไรอยู่", "อ่านถึงไหนแล้ว"]),
    ("read_aloud", "list", ["มีรายการอะไรให้อ่านบ้าง", "ดูรายการที่อ่านไว้"]),
    ("set_timer", "set", ["เตือนอีก {min} นาที", "ตั้งเวลา {min} นาที", "อีก {min} นาทีเตือนด้วย",
                          "ช่วยจับเวลา {min} นาที"]),
    ("set_timer", "list", ["มีตัวจับเวลาอะไรตั้งไว้บ้าง", "ดูรายการเตือนทั้งหมด"]),
    ("set_timer", "cancel", ["ยกเลิกตัวจับเวลา", "ยกเลิกการเตือน", "ไม่ต้องเตือนแล้ว ยกเลิก"]),
    ("set_timer", "watch", ["บอกเมื่อ {proc} รันเสร็จ", "รอจนกว่า {proc} จะปิด", "เตือนเมื่อดาวน์โหลดเสร็จ"]),
    ("files", "read", ["อ่านไฟล์ {file}", "ขอดูเนื้อหา {file}", "เปิด {file} ดูหน่อย", "ใน {file} เขียนอะไรไว้"]),
    ("files", "list", ["ดูว่าโฟลเดอร์ {folder} มีอะไรบ้าง", "มีไฟล์อะไรใน {folder}", "list ไฟล์ใน {folder}"]),
    ("files", "find", ["หาไฟล์ชื่อ {file}", "มีไฟล์ {pattern} อยู่ที่ไหน", "ค้นหาไฟล์ {pattern} ในโปรเจกต์"]),
    ("files", "grep", ["หาในโค้ดว่ามีคำว่า {word} ตรงไหน", "ค้นว่าคำ {word} อยู่ในไฟล์ไหน", "grep {word} ให้ที"]),
    ("files", "write", ["เขียนไฟล์ {file} ว่า {text}", "สร้าง {file} ใส่ข้อความ {text}"]),
    ("files", "undo", ["ย้อนกลับการแก้ไฟล์ล่าสุด", "undo การเขียนเมื่อกี้"]),
    ("files", "mkdir", ["สร้างโฟลเดอร์ {folder}", "mkdir {folder}"]),
    ("files", "move", ["ย้าย {file} ไป {folder}", "move {file} เข้า {folder}"]),
    ("shell", None, ["รัน {proc}", "รันคำสั่ง {proc} ให้หน่อย", "execute {proc}", "รัน {proc} ในโปรเจกต์นี้"]),
    ("act", "open", ["เปิด {app}", "เปิดโปรแกรม {app} ขึ้นมา", "เปิด {app} ที"]),
    ("act", "apps", ["มีโปรแกรมอะไรเปิดอยู่", "ดูแอปที่กำลังรัน"]),
    ("act", "focus", ["สลับไปหน้าต่าง {app}", "ไปที่ {app} หน่อย"]),
    ("act", "click", ["คลิกที่ {label}", "กดที่ {label}", "คลิกตรง {label}"]),
    ("act", "double_click", ["ดับเบิลคลิก {label}", "คลิกสองครั้งที่ {label}"]),
    ("act", "right_click", ["คลิกขวาที่ {label}", "กดคลิกขวาตรง {label}"]),
    ("act", "drag", ["ลาก {label} ไปทางขวา", "drag จาก {label} ไป"]),
    ("act", "scroll", ["เลื่อนลงหน่อย", "scroll ขึ้น", "เลื่อนหน้าลง"]),
    ("act", "type", ["พิมพ์ {text} ลงไป", "พิมพ์ข้อความ {text}"]),
    ("act", "hotkey", ["กด {key} ให้หน่อย", "กดปุ่ม {key}"]),
    ("act", "media", ["เล่นเพลงต่อ", "ปิดเสียงเพลง", "เพลงต่อไป", "หยุดเพลงชั่วคราว"]),
    ("act", "window", ["ย่อหน้าต่างนี้", "ปิดหน้าต่างนี้", "ขยายหน้าต่าง", "ปักหมุดหน้าต่างนี้"]),
    ("act", "system", ["ลดเสียงลงหน่อย", "เพิ่มความสว่าง", "เปิดโหมดมืด", "ล็อกหน้าจอ", "ปิดเสียงระบบ"]),
    ("act", "visual_click", ["คลิกที่ไอคอนส่งในหน้าจอ", "หาปุ่มส่งแล้วคลิกให้"]),
    ("act", "visual_point", ["ชี้จุดปุ่มบันทึก", "ชี้ตำแหน่งที่ปุ่มยืนยัน"]),
    ("act", "chain", ["คลิกปุ่มตกลงแล้วพิมพ์ชื่อ", "กดตกลงแล้วปิดหน้าต่าง"]),
    ("browser", "open", ["เปิดเว็บ {url} ให้หน่อย", "เปิดหน้า {url} ในเบราว์เซอร์"]),
    ("browser", "read", ["อ่านเนื้อหาในหน้าเว็บนี้", "เว็บนี้เขียนว่าอะไร"]),
    ("browser", "scroll", ["เลื่อนหน้าเว็บลง", "scroll หน้าเว็บขึ้น"]),
    ("browser", "tabs", ["มีแท็บอะไรเปิดอยู่", "ดูแท็บที่เปิดทั้งหมด"]),
    ("browser", "switch_tab", ["สลับไปแท็บ {app}", "ไปที่แท็บ {app}"]),
    ("browser", "snapshot", ["ดูองค์ประกอบในหน้าเว็บ", "snapshot หน้านี้"]),
    ("browser", "click", ["คลิกที่ ref {ref} ในหน้าเว็บ", "กดปุ่ม ref {ref}"]),
    ("browser", "fill", ["กรอกช่อง ref {ref} ว่า {text}", "พิมพ์ {text} ลงช่อง ref {ref}"]),
    ("browser", "press", ["กดปุ่ม Enter ในหน้าเว็บ", "press {key} ในหน้าเว็บ"]),
    ("browser", "back", ["ย้อนกลับไปหน้าก่อนหน้า", "back ไปหน้าเดิม"]),
    ("browser", "reload", ["โหลดหน้าใหม่", "refresh หน้านี้"]),
    ("browser", "new_tab", ["เปิดแท็บใหม่", "เปิด {url} ในแท็บใหม่"]),
    ("browser", "close_tab", ["ปิดแท็บนี้", "ปิดแท็บปัจจุบัน"]),
    ("browser", "media_tab", ["เล่นวิดีโอต่อในแท็บ", "เพลงในแท็บต่อไป"]),
    ("browser", "close", ["ปิดเบราว์เซอร์อัตโนมัติ", "ปิดหน้า automation"]),
    ("screen", "window", ["ตอนนี้หน้าต่างที่ใช้อยู่ชื่ออะไร", "ดูหน้าต่างที่ active"]),
    ("screen", "list_windows", ["มีหน้าต่างอะไรเปิดอยู่บ้าง", "ดูรายการหน้าต่างทั้งหมด"]),
    ("screen", "ui", ["ดูองค์ประกอบในหน้าต่างนี้", "อ่าน UI tree ของหน้าต่างนี้"]),
    ("screen", "clipboard", ["ในคลิปบอร์ดมีอะไร", "อ่านคลิปบอร์ดให้ที"]),
    ("screen", "clip_history", ["ดูประวัติคลิปบอร์ด", "คลิปบอร์ดก่อนหน้านี้มีอะไร"]),
    ("screen", "downloads", ["มีอะไรดาวน์โหลดเสร็จแล้ว", "ดูไฟล์ดาวน์โหลดล่าสุด"]),
    ("screen", "system", ["ดูสถานะระบบให้หน่อย", "เช็คสุขภาพเครื่อง"]),
    ("screen", "time", ["กี่โมงแล้ว", "ตอนนี้เวลาเท่าไหร่", "วันนี้วันที่เท่าไหร่"]),
    ("self_inspect", "status", ["ตอนนี้ระบบตั้งค่าอะไรไว้บ้าง", "ดูสถานะ hark หน่อย", "เช็คโควต้า API ให้ที"]),
    ("self_inspect", "configure", ["ตั้งค่า {setting} เป็น {val}", "เปลี่ยน {setting} เป็น {val}"]),
    ("recall_memory", None, ["ฉันเคยบอกอะไรเกี่ยวกับ {topic}", "จำได้ไหมว่า {topic}", "ค้นความจำเรื่อง {topic}"]),
    ("remember", None, ["จำไว้ว่า {fact}", "จดไว้นะว่า {fact}", "บันทึกไว้ในความจำว่า {fact}"]),
    ("dictate", "history", ["ดูประวัติที่ฉันพูดเมื่อเช้า", "ย้อนดูคำพูดก่อนหน้า", "ฉันพูดอะไรไว้บ้าง"]),
    ("dictate", "dictionary_add", ["สอนคำว่า {spoken} เป็น {canon}", "จดคำว่า {spoken} ให้เป็น {canon}"]),
    ("dictate", "dictionary_list", ["คำที่สอนไว้ในดิกมีอะไรบ้าง", "ดูพจนานุกรมของฉัน"]),
    ("dictate", "dictionary_remove", ["ลบคำว่า {spoken} ออกจากดิก", "เอาคำ {spoken} ออก"]),
    ("look", None, ["ดูหน้าจอหน่อย", "ดูจอตอนนี้", "screenshot หน้าจอ"]),
]

CLARIFY = ["ช่วยทำให้เสร็จหน่อย", "อันนั้นแหละ", "ทำให้หน่อยดิ", "เอาอันนั้น", "จัดให้ที"]

SLOTS = {
    "file": FILES, "folder": FOLDERS, "app": APPS, "word": WORDS, "pattern": PATTERNS,
    "url": URLS, "query": QUERIES, "min": [str(m) for m in MINUTES], "key": KEYS,
    "proc": PROCS, "text": TEXTS, "label": LABELS, "topic": TOPICS, "fact": FACTS,
    "spoken": SPOKEN, "canon": CANON, "setting": SETTINGS, "val": SETTING_VALS,
    "ref": [str(n) for n in (1, 2, 3, 4, 5, 7, 12)],
}

ROUNDABOUT_PRE = ["คือว่า", "พอดีว่า", "แบบว่า", "เมื่อกี้นะ", "คือแบบ", "เอ่อ"]
ROUNDABOUT_POST = ["ได้ไหม", "ให้หน่อยนะ", "ช่วยหน่อย", "ทีสิ", "หน่อยได้มั้ย"]
LONG_TAIL = [
    "แล้วบอกผลให้ฟังด้วย", "ฉันทำงานมาทั้งวันแล้ว", "เมื่อกี้เพิ่งเปิดเครื่องมา",
    "แล้วค่อยบอกว่าทำอะไรไปบ้าง", "ถ้าไม่ได้ก็บอกนะ", "ขอบใจล่วงหน้า",
]
WEIRD_SLANG = ["วะ", "ดิ", "อ่ะ", "น้า", "ที"]
WEIRD_MIX = [("open", "เปิด"), ("close", "ปิด"), ("check", "เช็ก"), ("show", "โชว์")]

rng = random.Random(SEED)


def fill(tpl: str) -> str:
    out = tpl
    for k, vals in SLOTS.items():
        token = "{" + k + "}"
        while token in out:
            out = out.replace(token, rng.choice(vals), 1)
    return out


def flavour(utt: str, fl: str) -> str:
    if fl == "plain":
        return utt
    if fl == "short":
        for tail in (" ให้หน่อย", " หน่อย", " ให้ที", " ที", " ช่วยหน่อย", " ได้ไหม", " น้า"):
            if utt.endswith(tail):
                utt = utt[: -len(tail)]
        return utt
    if fl == "roundabout":
        return f"{rng.choice(ROUNDABOUT_PRE)} {utt} {rng.choice(ROUNDABOUT_POST)}"
    if fl == "long":
        return f"{utt} {rng.choice(LONG_TAIL)}"
    if fl == "weird":
        if rng.random() < 0.5:
            return f"{utt} {rng.choice(WEIRD_SLANG)}"
        en, th = rng.choice(WEIRD_MIX)
        if th in utt:
            return utt.replace(th, en, 1)
        return utt + " " + en
    return utt


def main() -> int:
    seen: set[str] = set()
    rows: list[dict] = []
    flavours = ["plain", "plain", "roundabout", "long", "weird", "short"]
    # round-robin over intents so every action is covered evenly
    idx = 0
    attempts = 0
    while len(rows) < TARGET - len(CLARIFY) and attempts < 60000:
        attempts += 1
        tool, action, templates = INTENTS[idx % len(INTENTS)]
        idx += 1
        fl = rng.choice(flavours)
        utt = flavour(fill(rng.choice(templates)), fl)
        utt = " ".join(utt.split())
        if not utt or utt in seen:
            continue
        seen.add(utt)
        exp: dict = {"tool": tool}
        if action:
            exp["action"] = action
        rows.append({"id": f"g{len(rows) + 1:04d}", "split": "dev", "flavor": fl, "lang": "th",
                     "cat": tool, "utterance": utt, "expect": exp})
    for c in CLARIFY:
        if c not in seen:
            seen.add(c)
            rows.append({"id": f"g{len(rows) + 1:04d}", "split": "dev", "flavor": "weird", "lang": "th",
                         "cat": "clarify", "utterance": c, "expect": {"clarify": True}})
    rng.shuffle(rows)
    for i, r in enumerate(rows, 1):
        r["id"] = f"g{i:04d}"
    OUT.write_text("\n".join(json.dumps(r, ensure_ascii=False) for r in rows) + "\n", encoding="utf-8")
    from collections import Counter
    print("wrote", len(rows), "cases ->", OUT)
    print("flavours:", dict(Counter(r["flavor"] for r in rows)))
    print("tools:", dict(Counter(r["cat"] for r in rows)))
    print("unique utterances:", len({r["utterance"] for r in rows}))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
