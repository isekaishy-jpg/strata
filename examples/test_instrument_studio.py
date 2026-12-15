"""Optional Windows end-to-end smoke test. Requires Playwright and Edge."""
from pathlib import Path
from playwright.sync_api import sync_playwright
import argparse, tempfile, subprocess, sys, os
root=Path(__file__).resolve().parents[1]
parser=argparse.ArgumentParser()
parser.add_argument('--game',type=Path,help='Strata3D checkout to test with the saved bass')
parser.add_argument('--screens',type=Path)
args=parser.parse_args()
work=args.screens
if work:
    work.mkdir(parents=True,exist_ok=True)
with tempfile.TemporaryDirectory(dir=work) as folder:
 proc=subprocess.Popen([sys.executable,'-u','examples/instrument_studio.py','--no-browser','--work',folder],cwd=root,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,creationflags=subprocess.CREATE_NO_WINDOW)
 try:
    while True:
        url=proc.stdout.readline().decode().strip()
        if url.startswith('http'):break
        print(url)
        if proc.poll()!=None:raise ValueError('Cannot start server')
    with sync_playwright() as pw:
        b=pw.chromium.launch(headless=True,channel='msedge',args=['--mute-audio'])
        page=b.new_page(viewport={'width':1280,'height':880})
        errors=[]
        page.on('pageerror',lambda e:errors.append(str(e)))
        page.goto(url)
        def ready():
            page.wait_for_function("document.getElementById('status').innerText.startsWith('Ready') || document.getElementById('status').classList.contains('error')",timeout=15000)
            assert 'Ready' in page.inner_text('#status'),page.inner_text('#status')
        ready()
        if work: page.screenshot(path=work/'Studio.png',full_page=True)
        assert page.locator('#params input').count()==6
        assert page.locator('#params input').first.input_value()=='0.31'
        page.click('#play')
        page.wait_for_function('active')
        page.locator('#macros input').first.fill('0.87')
        ready()
        page.click('#layers button:nth-child(3)')
        ready()
        assert page.locator('#params input').count()==8
        page.select_option('#band','1')
        ready()
        assert page.evaluate('info.peak')>-70
        page.select_option('#band','-1')
        ready()
        page.click('#dry')
        ready()
        page.click('#wet')
        ready()
        page.click('#a')
        ready()
        page.click('#b')
        ready()
        page.click('#layers button:first-child')
        ready()
        page.select_option('#back','kick')
        page.wait_for_function('drum!==undefined && drum!==null')
        page.check('#mono')
        page.check('#speaker')
        page.click('#code')
        src=page.input_value('#src')
        page.fill('#src',src+'\nset=cutof=11\n')
        page.click('#apply')
        page.wait_for_function("document.getElementById('status').classList.contains('error')")
        print(page.inner_text('#status'))
        page.click('#undo')
        ready()
        page.click('#shape')
        page.locator('#params input').first.fill('0.26')
        ready()
        orig=page.evaluate('info.audio')
        page.on('dialog',lambda d:d.accept('Reload test'))
        page.click('#save')
        page.wait_for_function("document.getElementById('title').innerText==='Reload test'",timeout=15000)
        ready()
        assert page.evaluate('info.audio')==orig
        page.reload()
        ready()
        page.get_by_text('Reload test').first.click()
        ready()
        assert page.evaluate('info.audio')==orig
        print('Saved and reopened after reload',len(orig))
        saved=next((Path(folder)/'Saved').iterdir())
        assert saved.name in (saved/'audition.sscore').read_text()
        subprocess.run([Path(folder)/'instrument_render.exe',saved,Path(folder)/'test.wav','score','30','15','0','100'],check=True,stdout=subprocess.DEVNULL)
        print('Scored the saved variation in a fresh process')
        page.set_viewport_size({'width':375,'height':810})
        print('mobile width',page.evaluate('[innerWidth,document.documentElement.scrollWidth]'))
        if work: page.screenshot(path=work/'Mobile.png',full_page=True)
        page.get_by_text('Floor Kit',exact=False).first.click()
        ready()
        assert page.locator('#params input').count()==7
        page.get_by_text('Relay Flux',exact=False).first.click()
        ready()
        assert page.locator('#params input').count()==7
        assert not errors,errors
        b.close()
        if args.game:
            subprocess.run([root/'target/release/strata.exe','test','tools/src/music_checks.str','--both','--no-cache'],
                           env=dict(os.environ,STRATA_HOME=str(root),STRATA_TEST_BASS=str(saved.resolve())),
                           cwd=args.game,check=True)
 finally:
    proc.terminate()
    proc.wait()
