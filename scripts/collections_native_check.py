"""Collection use cases through real WebKit UI/IPC on a disposable authenticated X11 session."""
import sqlite3
from pathlib import Path
from clipboard_native_check import wait
from pinned_native_check import settled, scope, select_value


def page(c, collection_id=None, offset=0):
    return c.action('history_query', request={'query':'','regex':False,'kind':None,'pinnedOnly':False,'collectionId':collection_id,'offset':offset,'expectedRevision':None})


def app_menu(c, action):
    c.click('[aria-label="更多选项"]')
    c.click(f'[data-testid="{action}"]')


def paste(c, selector, text):
    # WebKitWebDriver send-keys drops non-BMP characters; use actual native paste and verify the draft.
    c.set('text',text=text);c.click(selector)
    c.key('key','--clearmodifiers','ctrl+a');c.key('key','--clearmodifiers','ctrl+v')
    wait(lambda:c.execute('return document.querySelector(arguments[0]).value===arguments[1]',[selector,text]),'exact native input including Unicode and whitespace')


def category_ui(c, name):
    app_menu(c, 'new-collection')
    paste(c, '#collection-name', name)
    c.click('.new-form .primary-button')
    wait(lambda:not c.execute('return !!document.querySelector("#collection-name")'), 'collection form committed')
    value=next(i for i in c.action('collections_list')['items'] if i['name']==name.strip())
    wait(lambda:c.execute('return document.querySelector("[aria-label=历史范围]").value===arguments[0]',['collection:'+value['id']]), 'new collection becomes query scope')
    settled(c,0)
    return value


def resize_sidebar(c):
    toggle = 'button[aria-label="分类侧栏"]'
    divider = '[role="separator"][aria-controls="collection-sidebar"]'
    c.click(toggle)
    assert not c.execute('return !!document.querySelector("#collection-sidebar input[type=range]")')
    x, y, width = c.execute('''
        const nav = document.querySelector("#collection-sidebar").getBoundingClientRect();
        const line = document.querySelector(arguments[0]);
        const x = Math.round(nav.right), y = Math.round(nav.top + nav.height * 0.75);
        return document.elementFromPoint(x, y) === line ? [x, y, nav.width] : null;
    ''', [divider])
    assert width == 184
    c.key('mousemove', '--window', c.window('^UClip$'), str(x), str(y), 'mousedown', '1')
    try:
        c.key('mousemove_relative', '--', '-20', '0')
        wait(lambda: c.execute('return document.querySelector("#collection-sidebar").offsetWidth === 164'), 'drag sidebar divider')
    finally:
        c.key('mouseup', '1')
    c.click(toggle)
    c.click(toggle)
    assert c.execute('return document.querySelector("#collection-sidebar").offsetWidth === 164')
    c.click(toggle)


def transfer_form(c, clip_id, mode):
    expected=next(i['revision'] for i in page(c)['items'] if i['id']==clip_id)
    wait(lambda:c.execute('return document.querySelector(`[data-clip-id="${arguments[0]}"]`)?.dataset.clipRevision===arguments[1]',[clip_id,expected]),'current transfer source revision reaches native list')
    settled(c)
    c.click(f'[data-clip-id="{clip_id}"] [data-row-main]')
    c.click(f'[data-clip-id="{clip_id}"] .row-more')
    c.click('[data-testid="copy-to-collection"]' if mode=='copy' else '[data-testid="move-to-collection"]')


def history_filters(c):
    return c.execute("""
        return [document.querySelector(".scope-control .filter-trigger").value,
                document.querySelector(".type-control .filter-trigger").value,
                document.querySelector("#history-search").value,
                document.querySelector(".regex-toggle").getAttribute("aria-pressed")];
    """)


def transfer_ui(c, clip_id, mode, destination):
    filters = history_filters(c)
    before={i['id'] for i in page(c,destination)['items']} if destination else set()
    transfer_form(c,clip_id,mode)
    select_value(c,'#transfer-collection',destination or '')
    c.click('.new-form .primary-button')
    wait(lambda:not c.execute('return !!document.querySelector("#transfer-collection")'), 'transfer commits and closes form')
    settled(c)
    if mode=='move':
        assert history_filters(c) == filters
        assert any(i['id']==clip_id for i in page(c,destination)['items'])
        return clip_id
    assert history_filters(c) == ['collection:' + destination, 'all', '', 'false']
    return next(i['id'] for i in page(c,destination)['items'] if i['id'] not in before)


def run(c,capture,close_settings):
    c.policy(enabled=False)
    assert not c.action('clipboard_status')['policy']['enabled']
    c.activate(c.window('^UClip$'))
    resize_sidebar(c)
    a=category_ui(c,'工作 🦀');b=category_ui(c,'素材')
    c.category_a,c.category_b=a['id'],b['id']
    app_menu(c,'new-collection');paste(c,'#collection-name',a['name'])
    before=page(c)['revision'];c.click('.new-form .primary-button')
    wait(lambda:c.execute('return document.querySelector("[role=alert]")?.textContent.includes("分类名称已存在")'),'duplicate name leaves form visible')
    assert page(c)['revision']==before
    c.click('[aria-label="关闭面板"]')

    app_menu(c,'rename-collection');paste(c,'#collection-name','我的素材')
    c.action('rename_collection',request={'id':b['id'],'name':'外部重命名','expectedRevision':'0'})
    c.click('.new-form .primary-button')
    wait(lambda:c.execute('return document.querySelector("[role=alert]")?.textContent.includes("数据已发生变化")'),'stale rename rejected')
    c.click('[aria-label="关闭面板"]')
    wait(lambda:c.execute('const scope = document.querySelector(arguments[0]); return scope?.value === arguments[1] && scope.textContent.trim() === arguments[2]',
                         ['.scope-control .filter-trigger','collection:'+b['id'],'\u5916\u90e8\u91cd\u547d\u540d']),
         'external rename refreshes label without changing scope')
    app_menu(c,'rename-collection');paste(c,'#collection-name','我的素材');c.click('.new-form .primary-button')
    wait(lambda:not c.execute('return !!document.querySelector("#collection-name")'),'rename commits')
    renamed=c.action('collections_list')['items'][1]
    assert renamed['id']==b['id'] and renamed['name']=='我的素材', renamed

    scope(c,'collection:'+a['id'])
    app_menu(c,'new-text');paste(c,'#clip-content','分类内新建 🦀\n  保留空白  ');c.click('.new-form .primary-button')
    wait(lambda:not c.execute('return !!document.querySelector("#clip-content")'),'manual text in current collection')
    source=page(c,a['id'])['items'][0]
    assert source['collectionId']==a['id']
    settled(c,1)
    select_value(c, '.type-control .filter-trigger', 'text')
    c.click('.regex-toggle')
    c.enter('#history-search', '分类内新建')
    settled(c,1)
    transfer_ui(c,source['id'],'move',b['id'])
    settled(c,0)
    assert page(c,a['id'])['total']==0
    assert page(c,b['id'])['items'][0]['capturedAt']==source['capturedAt']
    scope(c,'collection:'+b['id'])
    settled(c,1)
    copied=transfer_ui(c,source['id'],'copy',a['id'])
    assert copied!=source['id'] and page(c,b['id'])['total']==1
    assert c.action('clip_detail',id=copied,thumbnail=False)==dict(c.action('clip_detail',id=source['id'],thumbnail=False),id=copied)
    c.manual_source=source['id'];c.manual_copy=copied

    transfer_form(c,copied,'move')
    c.action('copy_clip',id=copied,paste=False)
    c.click('.new-form .primary-button')
    wait(lambda:c.execute('return document.querySelector("[role=alert]")?.textContent.includes("数据已发生变化")'),'stale move keeps identity in old category')
    assert page(c,a['id'])['total']==1 and page(c,b['id'])['total']==1
    c.click('[aria-label="关闭面板"]');settled(c)
    transfer_ui(c,copied,'move',None)
    settled(c,0)
    assert page(c,a['id'])['total']==0

    # Persistence failure must leave the user's draft and transaction revision untouched.
    database=next(Path(c.directory,'data').rglob('foundation.sqlite3'))
    with sqlite3.connect(database) as db:
        db.execute("CREATE TRIGGER fixture_category_failure BEFORE INSERT ON collection_changes BEGIN SELECT RAISE(ABORT,'fixture'); END")
    try:
        app_menu(c,'new-collection');c.enter('#collection-name','保留失败草稿')
        before=page(c)['revision'];c.click('.new-form .primary-button')
        wait(lambda:c.execute('return document.querySelector("[role=alert]")?.textContent.includes("本地保存失败")'),'safe category storage failure')
        assert c.execute('return document.querySelector("#collection-name").value')=='保留失败草稿'
        assert page(c)['revision']==before
        c.click('[aria-label="关闭面板"]')
    finally:
        with sqlite3.connect(database) as db:db.execute('DROP TRIGGER fixture_category_failure')
    print('PASS: sidebar resize, create/rename, move retains filters, copy opens target, stale transfer and failed-save draft retention',flush=True)

    c.type_copies=[]
    for kind,fields,payload in [('text',{'text':'外部分类文本'},'外部分类文本'),('image',c.image,c.image),('files',{'files':c.files},c.files)]:
        c.policy(enabled=True)
        before={i['id'] for i in page(c)['items']};c.set(kind,**fields)
        source=wait(lambda:next((i for i in page(c)['items'] if i['id'] not in before and i['kind']==kind),None),'external '+kind+' source')
        c.policy(enabled=False);scope(c,'all');settled(c)
        transfer_ui(c,source['id'],'move',b['id'])
        scope(c,'collection:'+b['id'])
        new_id=transfer_ui(c,source['id'],'copy',a['id'])
        assert new_id!=source['id']
        assert c.action('copy_clip',id=new_id,paste=False)['copied'];c.received(kind,payload)
        c.type_copies.append((new_id,kind,payload))
    assert all(Path(path).exists() for path in c.files)

    # A full destination tab cannot evict one of its records to make room for a copy.
    c.policy(maxItems=page(c,b['id'])['total']);settled(c)
    target=c.type_copies[-1][0];transfer_form(c,target,'copy')
    select_value(c,'#transfer-collection',b['id']);c.click('.new-form .primary-button')
    wait(lambda:c.execute('return document.querySelector("[role=alert]")?.textContent.includes("容量超出限制")'),'native copy capacity refusal')
    assert c.execute('return !!document.querySelector("#transfer-collection")')
    c.click('[aria-label="关闭面板"]');c.policy(maxItems=500)
    print('PASS: actual text/image/files move and independent copy, exact OS writeback, source files preserved and capacity failure retains form/source',flush=True)

    for n in range(27):c.action('create_text',text=f'分页分类 fixture {n:02}',collectionId=b['id'])
    scope(c,'collection:'+b['id'])
    wait(lambda:c.execute('return document.querySelector(".row-position")?.textContent==="1" && document.querySelector(".history-scroll").getAttribute("aria-busy")==="false"'), 'first rows with the full scroll extent')
    assert not c.execute('return !!document.querySelector(".pagination")')
    c.click('.clip-row:first-child .row-main')
    height, bottom = c.execute('const list=document.querySelector(".history-scroll"); const height=list.scrollHeight; list.scrollTop=height; return [height,list.scrollTop]')
    assert bottom > 0
    wait(lambda:c.execute('return [...document.querySelectorAll(".row-position")].at(-1)?.textContent==="31"'), 'direct scroll to the last category item')
    assert c.execute('const list=document.querySelector(".history-scroll");return [list.scrollHeight,list.scrollTop]') == [height,bottom]
    c.execute('document.querySelector(".history-scroll").scrollTop=0')
    wait(lambda:c.execute('return document.querySelector(".clip-row:first-child .row-position")?.textContent==="1"'), 'return to the first record')
    assert c.execute('return document.querySelector(".clip-row:first-child")?.classList.contains("selected")')
    scope(c,'collection:'+a['id']);settled(c,3)
    assert c.execute('return document.querySelector(".history-scroll").scrollTop===0 && document.querySelector(".row-position").textContent==="1"')
    c.enter('#history-search','分页分类 fixture 00');settled(c,0)
    scope(c,'all');settled(c,1)
    c.set('text',text='public wrong-selection sentinel');c.click('#history-search');c.key('key','--clearmodifiers','Return')
    wait(lambda:c.source.send({'op':'read','kind':'text'})['text']=='分页分类 fixture 00','global search Enter copies current valid result')
    c.enter('#history-search', '');scope(c,'collection:'+a['id']);settled(c,3)
    c.key('windowsize',c.window('^UClip$'),'480','650')
    # Wait for the WebView to relayout before WebDriver computes the footer button's position.
    wait(lambda:c.execute('return innerWidth===480 && innerHeight===650'), 'compact collection window resized')
    for theme in ['light','dark']:
        c.click('[data-testid="footer-settings"]');c.click(f'#theme option[value="{theme}"]')
        wait(lambda:c.execute('return document.documentElement.dataset.theme===arguments[0]',[theme]),'collection theme')
        close_settings();capture('collections-'+theme)
        assert c.execute('return document.documentElement.scrollWidth<=innerWidth')

    active_before = page(c)['total']
    trashed = []
    for text in ['purge visible fixture', 'purge filtered-out fixture']:
        clip_id = c.action('create_text', text=text)
        c.action('change_clip_deletion', request={
            'id': clip_id, 'expectedRevision': '0', 'deleted': True,
        })
        trashed.append(clip_id)
    scope(c, 'trash'); settled(c, 2)
    c.click(f'[data-clip-id="{trashed[0]}"] [data-row-main]')
    c.click(f'[data-clip-id="{trashed[0]}"] .row-more')
    c.click('[data-testid="purge-trash-selected"]')
    c.click('[data-testid="confirm-trash-purge"]'); settled(c, 1)
    assert not c.execute('return !!document.querySelector(arguments[0])',
                         [f'[data-clip-id="{trashed[0]}"]'])
    c.enter('#history-search', 'purge visible fixture'); settled(c, 0)
    app_menu(c, 'empty-trash')
    assert c.execute('return document.querySelector("[role=dialog]").textContent.includes(arguments[0])',
                     ['\u7b5b\u9009\u8303\u56f4\u4e4b\u5916'])
    c.click('[data-testid="confirm-trash-purge"]')
    wait(lambda: not c.execute('return !!document.querySelector("[data-testid=confirm-trash-purge]")'),
         'empty Trash confirmation closes after commit')
    c.enter('#history-search', ''); settled(c, 0)
    assert page(c)['total'] == active_before
    print('PASS: permanent Trash deletion and clearing hidden results, active history preserved', flush=True)

    c.expected_total=page(c)['total']
    print('PASS: fixed category scroll extent through a direct jump, continuous numbering, scope change, category-to-global search, correct Enter action and both themes at 480px',flush=True)


def verify_restart(c):
    categories=c.action('collections_list')['items']
    assert [(i['id'],i['name']) for i in categories]==[(c.category_a,'工作 🦀'),(c.category_b,'我的素材')], categories
    assert page(c)['total']==c.expected_total
    assert any(i['id']==c.manual_source and i['collectionId']==c.category_b for i in page(c,c.category_b,25)['items'])
    assert c.action('clip_detail',id=c.manual_source,thumbnail=False)['text']=='分类内新建 🦀\n  保留空白  '
    assert page(c,c.category_b,25)['total']==31
    for clip_id,kind,payload in c.type_copies:
        assert any(i['id']==clip_id and i['collectionId']==c.category_a for i in page(c,c.category_a)['items'])
        assert c.action('copy_clip',id=clip_id,paste=False)['copied'];c.received(kind,payload)
    assert not c.action('clipboard_status')['policy']['enabled']
