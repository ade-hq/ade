# ADE-924: draws the sketch of the own-key screens from the styles of ui/. No product code; probe branch only.
# usage: python3 sketch.py <repository> <output folder>
import json
import html, pathlib, re, shutil, sys
W = pathlib.Path(sys.argv[1]); OUT = pathlib.Path(sys.argv[2])
OUT.mkdir(parents=True, exist_ok=True); (OUT/'fonts').mkdir(exist_ok=True)
src = W/'ui/src'
order = ['styles.css','shell/themes/dark.css','shell/themes/light.css','shell/shell.css','shell/menus.css','shell/dropdown.css','core/core.css','overview/overview.css','usage/usage.css','accounts/accounts.css','accounts/account-plan.css']
css = '/* Copied unchanged from ui/src at 8fd0b0bb, in this order; only the font paths differ. */\n'
for f in order: css += f'\n/* ==== ui/src/{f} ==== */\n' + (src/f).read_text()
css = css.replace('url("/fonts/', 'url("fonts/')
(OUT/'adehq.css').write_text(css)
for f in ['inter-cyrillic-wght-normal.woff2','inter-latin-wght-normal.woff2','jetbrains-mono-regular.woff2','inter-OFL.txt','jetbrains-mono-OFL.txt']:
    shutil.copy(W/'ui/public/fonts'/f, OUT/'fonts'/f)
CHR='<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m9 6 6 6-6 6"/></svg>'
CHL='<svg class="icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="m15 6-6 6 6 6"/></svg>'
MORE='<svg class="icon" viewBox="0 0 24 24" fill="currentColor" aria-hidden="true"><circle cx="5" cy="12" r="1.8"/><circle cx="12" cy="12" r="1.8"/><circle cx="19" cy="12" r="1.8"/></svg>'
T = {
'ru': dict(lang='ru', theme='dark', settings='Настройки', nav=['Общие','Аккаунты','Навыки и MCP','Уведомления','Доступ'], back='Все настройки',
 accounts='Аккаунты', step=lambda n:f'Шаг {n} из 3', cancel='Отмена', backb='Назад',
 s1='Вставьте ключ API Anthropic', key='Ключ', where='Ключ создают в консоли Anthropic.', open='Открыть страницу ключей',
 kept='adehq хранит ключ в хранилище паролей этой системы. В журналах и копиях данных adehq его нет.', pays='Работа на ключе оплачивается отдельно от подписки.',
 check='Проверить', checking='Проверяем ключ…', noModel='Проверка только читает список моделей и не запускает агента.',
 wrong='Anthropic не принял этот ключ. Проверьте, что он скопирован целиком и не удалён в консоли.',
 silent='Anthropic не ответил за 10 секунд. Ключ не сохранён, он остался в поле.', again='Проверить ещё раз',
 locked='Ключ верный, но хранилище паролей закрыто. Откройте его в окне системы, и adehq сохранит ключ.', unlock='Открыть и сохранить',
 nostore='На этом компьютере не работает хранилище паролей, поэтому сохранить ключ негде. Включите KWallet или GNOME Keyring и повторите.',
 lan='Добавьте ключ в adehq на компьютере. По домашней сети он ушёл бы без шифрования.', gotit='Понятно',
 s2='Ключ работает', payer='Кто платит', payerv='Организация Anthropic …b1c9, со своего счёта API', sub='Подписка', subv='Не тратится',
 models='Модели', modelsv='9 моделей, список от Anthropic', modelsList='Показать модели', bal='Остаток', baln='Anthropic не сообщает его по этому ключу.', ballink='Посмотреть в консоли',
 next='Дальше', s3='Задайте предел', lim='Предел на ключ за 30 дней, $', more='Дополнительно', task='Предел на одну задачу, $ (можно не задавать)',
 stop='adehq останавливает агентов заранее. Сверх предела может уйти один ответ агента, который только начал работу: {sums}. Помощник агента считается как ещё один агент.',
 stopX='Ответ, который уже идёт, оплачивается и сверх предела: {sums} за каждого работающего агента. Помощник агента считается как ещё один агент.', upto='до {m} на {n}', cash='{v} $', outX='Предел для ключа есть и у OpenAI', small='Предела {l} мало для {n}: один ответ может стоить {m}. Другие модели начнут работу.',
 out='Траты других программ на этом ключе предел не видит.',
 yes='Дальше adehq не спрашивает о деньгах при каждом запуске: решает предел.', on='Включить', later='Пока не включать',
 name='Ключ API Anthropic', paid='Платный', ok='Ключ проверен', left='Остаток', spent='Потрачено', spentv='Не меньше 6,40 $ за 30 дней', spenth='Это подсчёт adehq по ценам Anthropic. В счёте может быть больше.',
 held='Отложено', heldv='2,48 $: два следующих ответа агента, который сейчас работает', limit='Предел', limitv='20 $ за 30 дней', checked='Проверен', checkedv='сегодня в 16:40',
 change='Изменить предел', off='Выключить', replace='Заменить ключ', remove='Удалить ключ',
 reachedChip='Предел достигнут', reached='Предел 20 $ достигнут. Два агента остановлены. Новые запуски станут возможны 3 января или сразу, если поднять предел.',
 spentR='Не меньше 19,10 $ за 30 дней', heldR='Нет', note='Записать остаток', noted='Около 13,60 $', notedh='По вашей записи 26 декабря: 20 $ минус подсчёт adehq.',
 legacy='Аккаунт платный: работа тратит деньги. Предела нет, поэтому остановить расход adehq не сможет.', setlimit='Задать предел', limitnone='Не задан', legacyName='Claude, папка с ключом',
 plan='План аккаунтов', primary='Основные аккаунты', overflow='Резервные аккаунты', overflowH='Используются, когда ни один основной аккаунт не подходит.', p1='Claude, основной', p2='Claude, второй',
 keys='Платные ключи', keysH='Начатая работа сама на ключ не переходит, даже после лимита или перезапуска.',
 agents='Новые агенты, когда подписок не хватает', reviews='Ревью', when='Когда брать ключ для ревью', atonce='Сразу', after='После подписок', atonceH='«Сразу» тратит кредиты раньше подписок. Это удобно, если они скоро сгорят.', cap='На этот проект за 30 дней, $', planlimit='Предел ключа: 20 $ за 30 дней', needlimit='Сначала задайте предел ключа.',
 save='Сохранить', add='Добавить платный ключ', rest='Осталось', warn2='Агенты и ревью смогут тратить деньги на этом ключе до предела.',
 limits='Лимиты', subrow='Claude, основной', subline='Неделя · сброс 29 декабря в 08:00', keyline='6,40 $ из 20 $ за 30 дней · место прибавится 3 января', pace='Расход в день', pacev='0,90 $', exp='Кредиты действуют до', expv='17 января, по вашей записи', pct='32 %', pct2='41 %',
 noprice='В adehq пока нет цены Claude Opus 5.7. Впишите её или выберите другую модель.', pin='Вход, $ за миллион токенов', pout='Ответ, $ за миллион токенов', ptitle='Цена модели', phint='Предел считается по этой цене, запас на кэш adehq прибавит сам.', pstale='Список цен от 3 декабря. Обновить его сейчас не удалось.', popen='Открыть цены Anthropic'),
'en': dict(lang='en', theme='light', settings='Settings', nav=['General','Accounts','Skills and MCP','Notifications','Access'], back='All settings',
 accounts='Accounts', step=lambda n:f'Step {n} of 3', cancel='Cancel', backb='Back',
 s1='Paste your Anthropic API key', key='Key', where='You create the key in the Anthropic console.', open='Open the keys page',
 kept='adehq keeps the key in this system’s password store. It is never in adehq’s logs or backups.', pays='Work on a key is billed separately from your subscription.',
 check='Check', checking='Checking the key…', noModel='The check only reads the list of models and starts no agent.',
 wrong='Anthropic did not accept this key. Check that you copied all of it and that it was not deleted in the console.',
 silent='Anthropic did not answer within 10 seconds. The key is not saved and is still in the field.', again='Check again',
 locked='The key is right, but the password store is locked. Unlock it in the system window and adehq will save the key.', unlock='Unlock and save',
 nostore='No password store is running on this computer, so there is nowhere to keep the key. Turn on KWallet or GNOME Keyring and try again.',
 lan='Add the key in adehq on your computer. Over the home network it would travel unencrypted.', gotit='OK',
 s2='The key works', payer='Who pays', payerv='Anthropic organization …b1c9, from its API account', sub='Subscription', subv='Not used',
 models='Models', modelsv='9 models, listed by Anthropic', modelsList='Show models', bal='Balance', baln='Anthropic does not tell it for this key.', ballink='See it in the console',
 next='Next', s3='Set a limit', lim='Limit for the key in 30 days, $', more='More', task='Limit for one task, $ (optional)',
 stop='adehq stops agents ahead of the limit. One answer of an agent that has just started can still go over it: {sums}. An agent’s helper counts as one more agent.',
 stopX='An answer already on its way is billed even over the limit: {sums} for each agent at work. An agent’s helper counts as one more agent.', upto='up to {m} on {n}', cash='${v}', outX='OpenAI has a limit for the key too', small='A limit of {l} is too low for {n}: one answer can cost {m}. Other models will start.',
 out='The limit does not see what other programs spend on this key.',
 yes='From here on adehq does not ask about money at each start: the limit decides.', on='Turn on', later='Not yet',
 name='Anthropic API key', paid='Paid', ok='Key checked', left='Balance', spent='Spent', spentv='At least $6.40 in 30 days', spenth='adehq’s own count at Anthropic’s prices. The bill can be higher.',
 held='Set aside', heldv='$2.48: the next two answers of the agent working now', limit='Limit', limitv='$20 in 30 days', checked='Checked', checkedv='today at 16:40',
 change='Change the limit', off='Turn off', replace='Replace the key', remove='Delete the key',
 reachedChip='Limit reached', reached='The $20 limit is reached. Two agents are stopped. New starts will be possible on January 3, or at once if you raise the limit.',
 spentR='At least $19.10 in 30 days', heldR='Nothing', note='Note the balance', noted='About $13.60', notedh='From your note of December 26: $20 minus adehq’s count.',
 legacy='This account is paid: work spends money. It has no limit, so adehq cannot stop the spending.', setlimit='Set a limit', limitnone='Not set', legacyName='Claude, folder with a key',
 plan='Account plan', primary='Primary accounts', overflow='Overflow accounts', overflowH='Used when no primary account fits.', p1='Claude, main', p2='Claude, second',
 keys='Paid keys', keysH='Work already started never moves to a key by itself, not even after a limit or a restart.',
 agents='New agents, when subscriptions run short', reviews='Reviews', when='When reviews take the key', atonce='At once', after='After subscriptions', atonceH='“At once” spends credit before subscriptions. Useful when the credit is about to expire.', cap='For this project in 30 days, $', planlimit='Limit of the key: $20 in 30 days', needlimit='Set the limit of the key first.',
 save='Save', add='Add a paid key', rest='Left', warn2='Agents and reviews can spend money on this key up to the limit.',
 limits='Limits', subrow='Claude, main', subline='Week · resets December 29 at 08:00', keyline='$6.40 of $20 in 30 days · more room on January 3', pace='Daily spend', pacev='$0.90', exp='Credits expire', expv='January 17, from your note', pct='32%', pct2='41%',
 noprice='adehq has no price for Claude Opus 5.7 yet. Type it or choose another model.', pin='Input, $ per million tokens', pout='Output, $ per million tokens', ptitle='Price of the model', phint='The limit counts with this price; adehq adds a margin for the cache.', pstale='Price list of December 3. It could not be renewed just now.', popen='Open Anthropic’s prices'),
}
def e(s): return html.escape(s, quote=True)
def btn(t, cls='', dis=False, typ='button'): return f'<button type="{typ}"{f" class={chr(34)}{cls}{chr(34)}" if cls else ""}{" disabled" if dis else ""}>{e(t)}</button>'
def muted(s): return f'<p class="muted">{e(s)}</p>'
def link(s): return f'<a href="#">{e(s)}</a>'
def warn(s, extra=''): return f'<div class="accounts-warning" role="alert"><p>{e(s)}</p>{extra}</div>'
def fact(k, v, sub=''): return f'<div><dt>{e(k)}</dt><dd><span>{v}</span>{sub}</dd></div>'
def mut(s): return f'<span class="muted">{e(s)}</span>'
def form(t, n, title, body, actions, after=''):
    return f'<form class="core-form accounts-form"><p class="muted">{e(t["step"](n))}</p><h4 style="margin:0">{e(title)}</h4>{body}<div class="core-form-actions">{actions}</div>{after}</form>'
def paste(t, msg='', act=None, busy=False, val='x'*40):
    b = f'<label for="k">{e(t["key"])}</label><input id="k" type="password" autocomplete="off" value="{val}"{" disabled" if busy else ""}>'
    b += msg or f'<p class="muted">{e(t["where"])} {link(t["open"])}</p>'
    b += muted(t['pays'])+muted(t['kept'])
    return form(t, 1, t['s1'], b, act or (btn(t['check'],'primary')+btn(t['cancel'],'quiet')))
def models(t): return f'{e(t["modelsv"])} {link(t["modelsList"])}'
def acct(t, name, chip, state, facts, extra='', actions=''):
    return f'<article class="account"><div class="account-line"><button type="button" class="account-toggle" aria-expanded="true">{CHR}<span class="account-label">{e(name)}</span></button><span class="ov-badge" data-status="warn">{e(t["paid"])}</span><span class="account-chip" data-state="{state}">{e(chip)}</span><span class="more-menu"><button type="button" class="icon-button quiet" aria-label="{e(t["replace"])}, {e(t["remove"])}">{MORE}</button></span></div><div class="account-details">{extra}<dl class="account-facts">{facts}</dl><div class="account-actions">{actions}</div></div></article>'
def card(t, kind):
    bal = fact(t['left'], e(t['baln']), link(t['ballink']))
    if kind=='noted': bal = fact(t['left'], e(t['noted']), mut(t['notedh']))
    if kind=='legacy':
        f = fact(t['spent'], e(t['spentv']), mut(t['spenth']))+fact(t['limit'], e(t['limitnone']))+bal+fact(t['payer'], e(t['payerv']))+fact(t['models'], models(t))
        return acct(t, t['legacyName'], t['ok'], 'configured', f, warn(t['legacy'], '<div class="core-form-actions">'+btn(t['setlimit'],'primary')+'</div>'))
    r = kind=='reached'
    f = fact(t['spent'], e(t['spentR' if r else 'spentv']), mut(t['spenth']))+fact(t['limit'], e(t['limitv']))+fact(t['held'], e(t['heldR' if r else 'heldv']))+bal+fact(t['payer'], e(t['payerv']))+fact(t['models'], models(t))+fact(t['checked'], e(t['checkedv']))
    acts = ('' if r else btn(t['change'])) + (btn(t['note'],'quiet') if kind=='told-not' else '') + btn(t['off'],'quiet')
    return acct(t, t['name'], t['reachedChip'] if r else t['ok'], 'expired' if r else 'configured', f, warn(t['reached'], '<div class="core-form-actions">'+btn(t['change'],'primary')+'</div>') if r else '', acts)
def sw(label, on, dis=False): return f'<label class="settings-switch"><span class="settings-switch-text">{e(label)}</span><input type="checkbox" role="switch"{" checked" if on else ""}{" disabled" if dis else ""}></label>'
def plan(t, kind):
    def row(n, extra=''): return f'<li class="account-plan-row"><div class="account-plan-row-head"><strong>{e(n)}</strong></div>{extra}</li>'
    on = kind=='on'; nolim = kind=='nolimit'
    k = muted(t['needlimit'] if nolim else t['planlimit'])
    k += '<div class="settings-group">'+sw(t['agents'], on, nolim)+sw(t['reviews'], on, nolim)+'</div>'
    if on: k += f'<div class="settings-row"><span class="settings-row-text">{e(t["when"])}</span><div class="segmented" role="group" aria-label="{e(t["when"])}"><button type="button" aria-pressed="false">{e(t["atonce"])}</button><button type="button" aria-pressed="true">{e(t["after"])}</button></div></div>'+muted(t['atonceH'])
    if on: k += f'<label class="account-plan-switch"><span>{e(t["cap"])}</span><span class="account-plan-value"><input type="text" inputmode="decimal" value="10"></span></label><p class="accounts-warning">{e(t["warn2"])}</p>'
    if nolim: k += '<div class="account-plan-footer">'+btn(t['setlimit'])+'</div>'
    return f'''<h4>{e(t["plan"])}</h4><form class="account-plan-form">
<section class="account-plan-list"><h5>{e(t["primary"])}</h5><ol>{row(t["p1"])}</ol></section>
<section class="account-plan-list"><h5>{e(t["overflow"])}</h5>{muted(t["overflowH"])}<ol>{row(t["p2"])}</ol></section>
<section class="account-plan-list"><h5>{e(t["keys"])}</h5>{muted(t["keysH"])}<ol>{row(t["name"], k)}</ol></section>
<div class="account-plan-footer">{btn(t["save"],"ov-button")}{btn(t["cancel"],"quiet")}</div></form>'''
def limits(t):
    def item(name, pct, w, line, obs=''): return f'<li class="usage-item"><button type="button" class="usage-row usage-limit" aria-expanded="false">{CHR}<span class="usage-name">{e(name)}</span><span class="usage-limit-value"><span class="ov-bar" aria-hidden="true"><span class="ov-bar-fill" style="inline-size:{w}%"></span></span><span class="usage-percent">{e(pct)}</span></span><span class="usage-limit-line"><span class="usage-limit-text">{e(line)}</span></span></button>{obs}</li>'
    obs = f'<dl class="usage-observations"><div class="usage-observation"><dt>{e(t["pace"])}</dt><dd>{e(t["pacev"])}</dd></div><div class="usage-observation"><dt>{e(t["exp"])}</dt><dd>{e(t["expv"])}</dd></div></dl>'
    return f'<h2>{e(t["limits"])}</h2><div class="usage"><div class="usage-list"><h3 class="usage-group-line">Claude Code</h3><ul>{item(t["subrow"], t["pct2"], 41, t["subline"])}{item(t["name"], t["pct"], 32, t["keyline"], obs)}</ul></div></div>'
def price(t):
    f = f'<form class="core-form accounts-form"><h4 style="margin:0">{e(t["ptitle"])}</h4>{warn(t["noprice"])}{money(t,"pin","4")}{money(t,"pout","20")}<p class="muted">{e(t["phint"])} {link(t["popen"])}</p>{muted(t["pstale"])}<div class="core-form-actions">{btn(t["save"],"primary")}{btn(t["cancel"],"quiet")}</div></form>'
    return f
def money(t, l, v): return f'<label for="{l}">{e(t[l])}</label><input id="{l}" type="text" inputmode="decimal" value="{v}">'
def two(t):
    f = fact(t['payer'], e(t['payerv']))+fact(t['sub'], e(t['subv']))+fact(t['bal'], e(t['baln']), link(t['ballink']))+fact(t['models'], models(t))
    return form(t, 2, t['s2'], f'<dl class="account-facts">{f}</dl>', btn(t['next'],'primary')+btn(t['cancel'],'quiet'))
# The sums come from the product's price list and the bounds of a launch (3.2 of the report), never from the text.
RATES = {x['model']: x['micros_per_mtok'] for x in sorted(json.loads((W/'crates/ade-core/src/usage/rates.json').read_text())['rates'], key=lambda x: x['from'])}
def largest(model):
    p = RATES[model]; claude = model.startswith('claude')
    return p['input']*(1.25 if claude else 2.5)/1e12*(200e3 if claude else 272e3) + p['output']/1e12*(32e3 if claude else 128e3)
def cash(t, v):
    v = f'{v:.2f}'.removesuffix('.00'); return t['cash'].format(v=v.replace('.', ',') if t['lang']=='ru' else v)
def sums(t, *models): return ', '.join(t['upto'].format(m=cash(t, largest(m)), n=n) for m, n in models)
ASTRA, SOL = ('gpt-6.3-astra', 'GPT-6.3 Astra'), ('gpt-6.2-sol', 'GPT-6.2 Sol')
def three(t, kind='anthropic', value=20):
    if kind=='anthropic': said = muted(t['stop'].format(sums=sums(t, ('claude-opus-5-6', 'Opus 5.6'), ('claude-fable-5-2', 'Fable 5.2')))+' '+t['out'])
    else:
        fits = [m for m in (ASTRA, SOL) if largest(m[0]) <= value]
        said = ''.join(warn(t['small'].format(l=cash(t, value), n=m[1], m=cash(t, largest(m[0])))) for m in (ASTRA, SOL) if m not in fits)
        said += f'<p class="muted">{e(t["stopX"].format(sums=sums(t, *fits)))} {e(t["out"])} {link(t["outX"])}</p>'
    return form(t, 3, t['s3'], money(t,'lim',str(value))+said+f'<p class="accounts-note">{e(t["yes"])}</p>', btn(t['on'],'primary')+btn(t['later'],'quiet'), f'<details class="accounts-steps"><summary>{e(t["more"])}</summary>{money(t,"task","")}</details>')
STATES = [
 ('01-paste', 'Step 1: the key goes in once', lambda t: paste(t, val='')),
 ('02-checking', 'Checking', lambda t: paste(t, f'<p role="status">{e(t["checking"])}</p>'+muted(t['noModel']), btn(t['check'],'primary',True)+btn(t['cancel'],'quiet'), True)),
 ('03-wrong-key', 'Wrong key', lambda t: paste(t, warn(t['wrong']))),
 ('04-no-answer', 'No answer from the vendor', lambda t: paste(t, warn(t['silent']), btn(t['again'],'primary')+btn(t['cancel'],'quiet'))),
 ('05-store-locked', 'Key store locked', lambda t: paste(t, warn(t['locked']), btn(t['unlock'],'primary')+btn(t['cancel'],'quiet'))),
 ('06-store-missing', 'No key store running (a server without a screen, a bare session)', lambda t: paste(t, warn(t['nostore']), btn(t['again'],'primary')+btn(t['cancel'],'quiet'))),
 ('07-home-network', 'A phone on the home network: the page is plain HTTP, so no field', lambda t: f'<div class="core-form"><h4 style="margin:0">{e(t["s1"])}</h4><p class="accounts-note">{e(t["lan"])}</p><div class="core-form-actions">{btn(t["gotit"])}</div></div>'),
 ('08-who-pays', 'Step 2: who pays and which models', two),
 ('09-limit', 'Step 3: the limit and the one yes', three),
 ('10-card', 'The account card; the balance is not told (the usual state for both vendors)', lambda t: card(t,'told-not')),
 ('11-card-noted', 'The balance the person noted by hand', lambda t: card(t,'noted')),
 ('12-limit-reached', 'Limit reached', lambda t: card(t,'reached')),
 ('13-old-account', 'A key account of before ADE-924, without a limit', lambda t: card(t,'legacy')),
 ('14-plan-off', 'The plan, as it starts: both switches off', lambda t: plan(t,'off')),
 ('15-plan-on', 'The plan with both switches on', lambda t: plan(t,'on')),
 ('16-plan-no-limit', 'The plan, a key without a limit cannot be switched on', lambda t: plan(t,'nolimit')),
 ('17-limits', 'Limits: a key as a row like the others', limits),
 ('18-price', 'A model without a known price; the price list could not be renewed', price),
 ('19-limit-openai', 'Step 3 for an OpenAI key: what can go over, for each agent at work', lambda t: three(t,'openai')),
 ('20-limit-low-openai', 'Step 3: a limit too low for one answer of a model says so when it is typed', lambda t: three(t,'openai',5)),
]
def page(t, name, body):
    nav = ''.join(f'<li><a class="settings-link" href="#"{" aria-current=page" if i==1 else ""}><span class="settings-link-text"><span class="settings-link-title">{e(n)}</span></span></a></li>' for i,n in enumerate(t['nav']))
    is_plan = 'plan' in name
    if 'limits' in name: return f'<!doctype html><html lang="{t["lang"]}" data-theme="{t["theme"]}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{e(name)}</title><link rel="stylesheet" href="adehq.css"></head><body><div class="workspace"><header class="app-header"><span class="wordmark">adehq</span></header><main class="section-page" data-section="limits">{body}</main></div></body></html>'
    if is_plan: inner = f'<section class="account-plan settings-section">{body}</section>'; shell = inner
    else:
        inner = f'<section class="settings-section"><div class="accounts"><div class="accounts-heading"><h3>{e(t["accounts"])}</h3></div><section class="accounts-client"><div class="accounts-client-head"><h4>{"Codex" if "openai" in name else "Claude Code"}</h4></div>{body}</section></div></section>'
        shell = f'<div class="settings" data-picked><nav class="settings-nav"><ul>{nav}</ul></nav><div class="settings-content"><a class="settings-back" href="#">{CHL}{e(t["back"])}</a>{inner}</div></div>'
    return f'<!doctype html><html lang="{t["lang"]}" data-theme="{t["theme"]}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1"><title>{e(name)}</title><link rel="stylesheet" href="adehq.css"></head><body><div class="workspace"><header class="app-header"><span class="wordmark">adehq</span></header><main class="section-page" data-section="settings">{shell}</main></div></body></html>'
for lang,t in T.items():
    board=''
    for name,cap,fn in STATES:
        (OUT/f'{name}.{lang}.html').write_text(page(t,name,fn(t)))
        board += f'<section><h2>{e(cap)}</h2><p><a href="{name}.{lang}.html">{name}.{lang}.html</a></p><div><iframe title="800x600" width="800" height="600" src="{name}.{lang}.html"></iframe><iframe title="390x844" width="390" height="844" src="{name}.{lang}.html"></iframe></div></section>'
    other='en' if lang=='ru' else 'ru'
    (OUT/f'board.{lang}.html').write_text(f'<!doctype html><html lang="en"><head><meta charset="utf-8"><title>ADE-924 sketch, {lang}</title><style>body{{font:16px/1.5 system-ui;margin:24px;background:#777;color:#fff}}a{{color:#fff}}section>div{{display:flex;gap:24px;align-items:flex-start;overflow-x:auto}}iframe{{border:0;flex:none;background:#fff}}</style></head><body><h1>ADE-924 sketch, {lang} ({t["theme"]} theme)</h1><p>800x600 and 390x844. The other language: <a href="board.{other}.html">{other}</a></p>{board}</body></html>')
print(len(list(OUT.glob('*.html'))), sum(f.stat().st_size for f in OUT.rglob('*') if f.is_file()))
