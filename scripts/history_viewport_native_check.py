"""Native WebKit scroll checks against real history refreshes and controlled late resizes."""


def run(invoke, execute, click, wait, capture):
    for index in range(24):
        assert invoke('create_text', {'text': f'滚动稳定性合成记录 {index}', 'collectionId': None})['ok']
    wait(lambda: execute('return !!document.querySelector(\'[data-history-index="10"]\') && document.querySelector(".history-scroll").getAttribute("aria-busy")==="false" && document.querySelector(".uc-statusbar .uc-status-summary").textContent==="27 条记录"'), 'initial window with all 27 records in the scroll extent')
    height = execute('return document.querySelector(".history-scroll").scrollHeight')
    assert execute('return document.querySelector(".history-space").getBoundingClientRect().height') == 27 * 75 - 7
    assert execute('return [...document.querySelectorAll(".clip-row")].every(e=>e.getBoundingClientRect().height===68)')
    execute('''
      const viewport=document.querySelector('.history-scroll'), row=viewport.querySelectorAll('[data-clip-id]')[10];
      viewport.scrollTop+=row.getBoundingClientRect().top-viewport.getBoundingClientRect().top-18;
      const entry=row.querySelector('[data-row-main]');
      entry.click();
      entry.focus({preventScroll:true});
      window.__scrollFixture={id:row.dataset.clipId,offset:row.getBoundingClientRect().top-viewport.getBoundingClientRect().top,ready:false};
      requestAnimationFrame(()=>requestAnimationFrame(()=>window.__scrollFixture.ready=true)); return true;
    ''')
    wait(lambda: execute('return window.__scrollFixture.ready'), 'user scroll settled')

    def aligned():
        return execute('''const f=window.__scrollFixture,v=document.querySelector('.history-scroll'),r=[...v.querySelectorAll('[data-clip-id]')].find(e=>e.dataset.clipId===f.id);return !!r && Math.abs(r.getBoundingClientRect().top-v.getBoundingClientRect().top-f.offset)<=1''')

    assert not execute('return !!document.querySelector(".detail-panel")'), 'single click opened details'
    added = invoke('create_text', {'text': '顶部插入的合成记录', 'collectionId': None})
    assert added['ok']
    wait(lambda: execute('return document.querySelector(".uc-statusbar .uc-status-summary").textContent==="28 条记录" && document.querySelector(".history-scroll").getAttribute("aria-busy")==="false"'), 'background insertion reached main UI')
    assert execute('return document.querySelector(".history-scroll").scrollHeight') == height + 75
    assert aligned(), 'prepending a record moved the record being read'
    assert execute('return document.querySelector(".clip-row.selected").dataset.clipId===window.__scrollFixture.id'), 'background insertion changed selection'

    # Resize an offscreen row as a delayed media layout would, without capture privileges.
    execute('document.querySelector(".clip-row").style.height="140px";return true')
    wait(aligned, 'late row expansion preserves viewport')
    assert execute('return document.querySelector(".history-scroll").scrollHeight') == height + 75
    execute('document.querySelector(".clip-row").style.height="";return true')
    wait(aligned, 'late row collapse preserves viewport')

    selector = '[data-clip-id="' + execute('return window.__scrollFixture.id') + '"]'
    base_width = execute('return innerWidth')
    list_width = execute('return document.querySelector(".history-panel").clientWidth')
    click(selector + ' .row-more')
    execute("""
      const items = document.querySelectorAll('.action-menu [role=menuitem]');
      [...items].find(item => item.textContent.trim() === '查看完整内容').click();
    """)
    wait(lambda: execute('return !!document.querySelector(".detail-panel")?.clientHeight'), 'preview opened')
    if execute('return screen.availWidth') >= base_width + 380 and not invoke('is_window_maximized', {})['value']:
        wait(lambda: execute('return innerWidth') == base_width + 360, 'details expand the window to the right')
        wait(lambda: execute('return document.querySelector(".history-panel").clientWidth') >= list_width - 1, 'list keeps its width')
    click('.uc-panel-close-btn')
    wait(lambda: execute('return innerWidth') == base_width, 'details restore the original window width')
    wait(aligned, 'preview return preserves viewport')

    # Opening preview in the same task as a programmatic scroll must save the
    # pre-hide DOM snapshot even before the asynchronous scroll event fires.
    execute('''
      const v=document.querySelector('.history-scroll');v.scrollTop+=112;
      const r=[...v.querySelectorAll('[data-clip-id]')].find(e=>e.getBoundingClientRect().bottom>v.getBoundingClientRect().top);
      window.__scrollFixture={id:r.dataset.clipId,offset:r.getBoundingClientRect().top-v.getBoundingClientRect().top};
      v.dispatchEvent(new KeyboardEvent('keydown',{key:' ',code:'Space',bubbles:true,cancelable:true}));return true;
    ''')
    wait(lambda: execute('return !!document.querySelector(".detail-panel")?.clientHeight'), 'preview opened before scroll event')
    click('.uc-panel-close-btn')
    wait(aligned, 'pre-hide snapshot survives preview without a scroll event')

    click('.search-toggle')
    click('[aria-label="内容类型"]')
    click('.action-menu button[value="image"]')
    wait(lambda: execute('return document.querySelectorAll(".clip-row").length===0 && document.querySelector(".history-scroll").getAttribute("aria-busy")==="false"'), 'explicit filter completed')
    assert execute('return document.querySelector(".history-scroll").scrollTop===0')
    click('.uc-statusbar .uc-active-filter-chip')
    wait(lambda: execute('return document.querySelector(".row-position")?.textContent==="1" && document.querySelector(".uc-statusbar .uc-status-summary").textContent==="28 条记录"'), 'filter cleared')
    assert execute('return document.querySelector(".history-scroll").scrollTop===0')

    added = invoke('create_text', {'text': '顶部浏览时的新记录', 'collectionId': None})
    assert added['ok']
    wait(lambda: execute('return document.querySelector(".clip-row").dataset.clipId===arguments[0]', [added['value']]), 'top follows newest record')
    assert execute('return document.querySelector(".history-scroll").scrollTop===0')
    capture('stable-scroll-main')
    print('PASS viewport: fixed 68px rows and initial extent, background prepend and selection, late expansion/collapse, preview return, filter reset and top-follow', flush=True)
