# Re-runnable probe: feed a real wav as the system mic in headless Chromium,
# then click callBtn and read the Live transcript.
# Usage: python scripts/voice_test.py <wav_path> [url]
import sys
import time
from pathlib import Path
from playwright.sync_api import sync_playwright

WAV = sys.argv[1]
URL = sys.argv[2] if len(sys.argv) > 2 else "http://127.0.0.1:7865/"

with sync_playwright() as p:
    browser = p.chromium.launch(args=[
        f"--use-file-for-fake-audio-capture={WAV}",
        "--use-fake-device-for-media-stream",
        "--use-fake-ui-for-media-stream",
        "--autoplay-policy=no-user-gesture-required",
    ])
    ctx = browser.new_context(permissions=["microphone"])
    page = ctx.new_page()
    page.goto(URL, wait_until="domcontentloaded")
    page.wait_for_timeout(1500)
    print("title:", page.title())
    print("callBtn visible:", page.locator("#callBtn").is_visible())
    page.click("#callBtn")
    for i in range(18):
        page.wait_for_timeout(2000)
        ph = (page.locator("#stagePhase").inner_text() or "").strip()
        sub = (page.locator("#stageSubtitle").inner_text() or "").strip()[:160]
        msgs = page.locator(".msg").count()
        print(f"t+{(i+1)*2}s phase={ph!r} msgs={msgs} sub={sub!r}")
        if msgs >= 1:
            break
    page.wait_for_timeout(6000)
    print("MSGS:", [m.strip()[:700] for m in page.locator(".msg").all_inner_texts()[-6:]])
    browser.close()
