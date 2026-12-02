#!/usr/bin/env python3
"""Exercise shipped account views and asynchronous routing in the pinned VM."""
import argparse,json,subprocess
from pathlib import Path
from check_agent_admission import APP,PREFIX

def main():
    p=argparse.ArgumentParser();p.add_argument('vm',type=Path);p.add_argument('--output',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
    source=(APP/'bundle/main.splash').read_text()
    recovery=source[source.index('A.recover_native = fn('):source.index('A.saved_label = fn(')]
    helpers=source[source.index('A.begin_setup = fn('):source.index('A.fields_changed = fn(')]
    # The pool glossary on the New Pool sheet reads the device's zone through this.
    optional=source[source.index('A.recipient_optional=fn('):source.index('A.recipient_option_detail=fn(')]
    start=source.index('        if H.page == "provider_accounts" {View{')
    pages=source[start:source.index('        if A.sub_page() &&',start)]
    pool_start=source.index('        if H.page == "pool_create" && H.pool_create!=nil')
    pool_page=source[pool_start:source.index('        if H.page=="web_connections"',pool_start)]
    fixture='''
let Down=3 let Right=2 let Overlay=4
mod.widgets.RINX_FIELD=1
mod.widgets.RINX_INFO_BG=1 mod.widgets.RINX_INFO_FG=1
mod.widgets.HagencyList=base mod.widgets.HagencyFitRow=base mod.widgets.HagencyRowBody=base mod.widgets.HagencyRowIcon=base
mod.widgets.HagencyRowGlyph=base mod.widgets.HagencyListText=base mod.widgets.HagencyWrapTitle=base mod.widgets.HagencyWrapSubtitle=base
mod.widgets.HagencyChevron=base mod.widgets.HagencyRowCover=base
mod.widgets.HagencyFace=base mod.widgets.HagencyFaceLarge=base mod.widgets.HagencyFaceMedium=base mod.widgets.HagencyFacePull=base
mod.widgets.HagencyFaceSheet=base mod.widgets.HagencyFaceSheetRow=base mod.widgets.HagencyFaceSheetGap=base mod.widgets.HagencyFaceChoice=base mod.widgets.HagencyFaceChoiceBody=base
mod.widgets.HagencyFacePick=base mod.widgets.HagencyFacePickRing=base mod.widgets.HagencyFaceName=base mod.widgets.HagencyFaceChoiceTap=base mod.widgets.HagencyFaceHero=base mod.widgets.HagencyFaceHeroRing=base
mod.rinx_avatars=[0,1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19]
let Inset={} let Align={}
mod.widgets.HagencyColumn=base mod.widgets.HagencyLargeTitle=base mod.widgets.HagencyListNote=base mod.widgets.HagencyListLabel=base
mod.widgets.HagencyListRow=base mod.widgets.HagencyListBody=base mod.widgets.HagencyListValue=base mod.widgets.HagencyListDivider=base
mod.widgets.HagencyListTap=base mod.widgets.HagencyListTitle=base mod.widgets.HagencyAccentText=base mod.widgets.RINX_MUTED=1
mod.widgets.HagencyListTall=base mod.widgets.HagencyListSubtitle=base mod.widgets.HagencyCheck=base
mod.widgets.HagencyPreset=base mod.widgets.HagencyPresetOn=base mod.widgets.HagencyInputWaiting=base mod.widgets.HagencyNumberInputWaiting=base mod.widgets.HagencyPresetWaiting=base mod.widgets.HagencyTermTitle=base
mod.widgets.HagencyPullValue=base mod.widgets.HagencyPullText=base mod.widgets.HagencyPullHint=base mod.widgets.HagencyPullArrow=base
mod.widgets.HagencyMark=base mod.widgets.HagencyMarkText=base mod.widgets.HagencyMarkTile=base mod.widgets.HagencyMarkGlyph=base
mod.widgets.HagencyMenu=base mod.widgets.HagencyMenuBody=base mod.widgets.HagencyMenuDivider=base mod.widgets.HagencySpinner=base
mod.widgets.RINX_SPACING=1 mod.widgets.RINX_TEXT_SCALE=1 mod.widgets.RINX_DANGER_FG=1 mod.rinx_icons.connection=1 mod.rinx_icons.close=1 mod.rinx_icons.cpu=1 mod.rinx_icons.chevron_back=1
H.ux.accountId="" H.ux.resourceJourney=false
H.owner={accountId:"" accountLabel:"" accountTab:"login" creatingPool:false setupOpen:false}
A.resource_title=fn(r){return r.model}
A.tokens=fn(v){return ""+v+" M"}
mod.rinx_icons.person=1
mod.rinx_icons.device=1
H.account_list_epoch=0 H.account_pending_open=true
H.enrollment_models_open=false
H.account_models=nil H.account_models_attempted=false H.account_models_epoch=0 H.enrollment_draft=nil
H.page="provider_accounts" H.account_inventory=nil H.account_detail=nil H.account_id="account_original" H.account_after=nil H.account_resource_after=nil H.agents_pools=nil
H.wizard={step:0 resource:nil admission:nil}
H.entry_role=""
A.navigate=fn(page){H.page=page}
A.reasoning_label=fn(effort){return effort}
A.reasoning_note=fn(effort){return ""}
A.refresh=fn(){if H.page=="provider_accounts"{A.open_accounts(H.account_after)}else{A.open_account(H.account_id,H.account_resource_after)}}
A.open_resource=fn(id){H.page="resource_detail" H.resource_id=id}
let row={id:"account_original" identityKey:"identity_one" kind:"managed_namespace" runtime:"codex" state:"active" ordinal:1 revision:"revision" profile:"codex-default-namespace-v1" readiness:"unknown" resourceCount:1}
let inventory={protocol:"hagency-management-v1" observedAtMs:1000 accounts:[row] account:nil resources:[] nextAfter:nil}
let detail={protocol:"hagency-management-v1" observedAtMs:1000 accounts:[] account:row resources:[{id:"resource_original" model:"Coding model"}] nextAfter:nil}
let second={id:"account_second" identityKey:"identity_one" kind:"managed_namespace" runtime:"codex" state:"active" ordinal:2 revision:"revision" profile:"codex-default-namespace-v1" readiness:"subscription" resourceCount:0}
let claude={id:"account_claude_code" kind:"local_configuration" runtime:"claude" state:"active" revision:"revision_claude" readiness:"subscription" resourceCount:1}
let octos={id:"account_octos_coding" kind:"local_configuration" runtime:"octos" state:"active" revision:"revision_octos" profile:"coding" readiness:"unknown" resourceCount:0}
let octos_eval={id:"account_octos_eval" kind:"local_configuration" runtime:"octos" state:"active" revision:"revision_octos_eval" profile:"eval-kimi" readiness:"unknown" resourceCount:1}
A.open_personal_agents=fn(after,page){H.page="personal_agents"}
H.pool_create=nil H.pool_create_seq=0 H.glossary_open=""
'''
    cases={
      'fresh_setup_entry':('', 'A.begin_setup()\nassert(H.page=="provider_accounts" && H.calls.len()==2 && H.calls[0].service=="hagency.accounts.list" && H.calls[1].service=="hagency.resources.list")'),
      'new_resource_entry':('', 'A.new_resource()\nassert(H.page=="provider_accounts" && H.calls.len()==2 && H.calls[0].service=="hagency.accounts.list" && H.calls[1].service=="hagency.resources.list")'),
      'removed_provider_wizard_entry':('H.wizard.step=2', 'A.begin_setup()\nassert(H.page=="provider_accounts" && H.calls.len()==2 && H.calls[0].service=="hagency.accounts.list" && H.calls[1].service=="hagency.resources.list")'),
      'retained_setup_entry':('H.wizard.step=3 H.wizard.resource={resourceId:"original"}', 'A.begin_setup()\nassert(H.page=="wizard" && H.wizard.resource.resourceId=="original" && H.calls.len()==0)'),
      'pending_setup_entry':('H.command={commandId:"original"}', 'A.begin_setup()\nassert(H.page=="provider_accounts" && H.command.commandId=="original" && H.calls.len()==2 && H.calls[0].service=="hagency.accounts.list" && H.calls[1].service=="hagency.resources.list")'),
      'retirement_entry':('H.page="provider_account" H.account_detail=detail row.resourceCount=0','button("account_retire").on_click()\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.retire" && H.calls[0].args.accountId==row.id)'),
      'retirement_bound':('H.page="provider_account" H.account_detail=detail row.resourceCount=1','assert(button("account_retire")==nil)'),
      'retirement_retired':('H.page="provider_account" H.account_detail=detail row.state="retired"','assert(button("account_retire")==nil)\nassert(has(A.t("Hagency no longer uses this account space. Provider sign-out has not been verified; credentials are retained.","Hagency 已停用此账号空间。模型服务商的退出登录尚未验证；凭据仍保留。")))'),
      'retirement_pending':('H.page="provider_account" H.account_detail=detail row.resourceCount=0 H.command={service:"original"}','assert(!button("account_retire").enabled)\nbutton("account_retire").on_click()\nassert(H.calls.len()==0)'),
      'enrollment_context':('H.page="account_enrollment" H.enrollment_draft={account:{accountId:row.id expectedRevision:row.revision} model:{label:"Coding" model:"gpt-5.6-sol" sharedReasoning:["medium","high"]} reasoning:"medium" tokens:"1000"}', 'assert(has("Coding") && has("account_original"))\nassert(has(A.t("Declared monthly token limit","声明的每月 token 上限")))\nbutton("enrollment_review").on_click()\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.enroll" && H.calls[0].args.monthlyTokens==1000)'),
      'enrollment_back':('H.page="account_enrollment" H.enrollment_draft={account:{accountId:row.id expectedRevision:row.revision} model:{label:"Coding" model:"gpt-5.6-sol" sharedReasoning:["medium"]} reasoning:"medium" tokens:"1000"}', 'button("enrollment_back").on_click()\nassert(H.page=="provider_account" && H.calls.len()==1 && H.calls[0].service=="hagency.accounts.get")'),
      'enrollment_pending':('H.page="account_enrollment" H.command={service:"original"} H.enrollment_draft={account:{accountId:row.id expectedRevision:row.revision} model:{label:"Coding" model:"gpt-5.6-sol" sharedReasoning:["medium"]} reasoning:"medium" tokens:"1000"}', 'assert(!button("enrollment_review").enabled)\nbutton("enrollment_review").on_click()\nassert(H.calls.len()==0)'),
      'prepare_review':('H.page="account_prepare"','assert(has(A.t("Add your Codex account", "添加你的 Codex 账号")))\nassert(has(A.t("Next: sign in on the provider’s page", "下一步：在服务商页面登录")))\nbutton("account_prepare_confirm").on_click()\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.prepare")'),
      'prepare_cancel':('H.page="account_prepare"','button("account_prepare_cancel").on_click()\nassert(H.page=="provider_accounts" && H.calls[0].service=="hagency.accounts.list")'),
      'prepare_busy':('H.page="account_prepare" H.busy=true','assert(!button("account_prepare_confirm").enabled)\nbutton("account_prepare_confirm").on_click()\nassert(H.calls.len()==0)'),
      'prepare_pending':('H.page="account_prepare" H.command={service:"hagency.accounts.prepare"}','assert(!button("account_prepare_confirm").enabled)\nbutton("account_prepare_confirm").on_click()\nassert(H.calls.len()==0)'),
      'prepare_entry':('H.account_inventory=inventory','button("account_prepare_review").on_click()\nassert(H.page=="provider_accounts" && H.calls.len()==1 && H.calls[0].service=="hagency.onboarding.status")\nH.callback({state:"active"})\nassert(H.page=="account_prepare")'),
      'prepare_needs_setup':('H.account_inventory=inventory A.dev_open=fn(page,from){H.page=page}','button("account_prepare_review").on_click()\nH.callback({state:"uninitialized"})\nassert(H.page=="pool_device_setup" && H.calls.len()==1)'),
      'prepare_late_setup':('H.account_inventory=inventory','button("account_prepare_review").on_click()\nH.page="overview"\nH.callback({state:"active"})\nassert(H.page=="overview")'),
      'loading':('H.busy=true','assert(has(A.t("Reading accounts…","正在读取账号…")))\nassert(button("account_prepare_review")==nil && !button("owner_setup").enabled)'),
      'failed':('','assert(has(A.t("Account list unavailable","账号列表暂不可用")))\nassert(!has(A.t("No Codex account yet","还没有 Codex 账号")))'),
      'empty':('H.account_inventory=inventory inventory.accounts=[]','assert(has(A.t("No Codex account yet","还没有 Codex 账号")) && !has(A.t("Not connected yet","尚未接入")))\nassert(button("account_prepare_review").enabled && button("agents_new_pool").enabled && button("account_open")==nil && button("account_pending_toggle")==nil)'),
      # New Pool once: its menus choose Codex, Claude Code or Octos, so the page lists none of them.
      'tools_in_menus':('H.account_inventory=inventory inventory.accounts=[row,claude,octos] A.dev_open=fn(page,from){H.page=page}','assert(!has("CODEX") && !has("CLAUDE CODE") && !has("OCTOS") && has(A.t("SIGN-INS","登录")) && has(A.t("DEVICE","设备")) && !has(A.t("OTHER RECORDS","其他记录")))\nassert(has(A.t("Connect a Codex Account","接入 Codex 账号")) && has(A.t("New Pool","新建资源池")) && !has(A.pool_login_text(claude)) && !has(A.pool_login_text(octos)))\nassert(button("account_local_pool")==nil && button("account_codex_pool")==nil && button("octos_new_pool")==nil && button("octos_view_pool")==nil)\nassert(has(A.t("Each pool is a coding agent on this computer; its name and face show only on this device. Claude Code is connected under My Agents; Octos uses this computer’s own profiles.","每个资源池就是这台电脑上的一个编码智能体，名称和头像只在本机显示。Claude Code 在「我的 Agent」中接入；Octos 直接使用这台电脑上的配置。")))\nbutton("owner_setup").on_click()\nassert(H.page=="pool_device")'),
      'shared_identity':('H.account_inventory=inventory inventory.accounts=[row,second]','assert(has(A.t("Codex account ","Codex 账号 ")+"1 · "+A.account_kind(row)+" 1") && has(A.t("Codex account ","Codex 账号 ")+"1 · "+A.account_kind(row)+" 2"))\nassert(has(A.t("These login records share a recorded account identity. Actions apply to the selected login only.","这些登录记录关联同一账号身份。操作仅作用于所选登录记录。")))\nassert(has(A.t("Subscription login observed","已检测到订阅登录")))'),
      'unconfirmed_closed':('H.account_inventory=inventory row.identityKey=nil H.account_pending_open=false','assert(has(A.t("Unconfirmed records","待确认记录")) && has("1") && button("account_record_open")==nil)\nbutton("account_pending_toggle").on_click()\nassert(H.account_pending_open)'),
      'managed':('H.account_inventory=inventory','assert(has(A.t("Codex account ","Codex 账号 ")+"1"))\nassert(has(A.t("Login status not verified · pools: 1","登录状态未验证 · 已有 1 个资源池")))\nbutton("account_open").on_click()\nassert(H.calls[0].service=="hagency.accounts.get" && H.calls[0].args.id=="account_original")'),
      # Claude Code as this computer has it set up is a coding agent of its own, not a record to confirm; New Pool's menu offers it.
      'claude_code_in_menu':('H.account_inventory=inventory inventory.accounts=[row,claude]','let g=A.account_groups()\nassert(g.local.len()==1 && g.unconfirmed.len()==0 && g.known.len()==1)\nbutton("agents_new_pool").on_click()\nassert(H.page=="pool_create" && H.pool_create.account==nil && H.calls.len()==1 && H.calls[0].service=="hagency.accounts.list")\nH.host_callback({is_ok:true data:{accounts:[row,claude]}})\nassert(H.pool_create.account==nil && A.pool_tools(H.pool_create.accounts).len()==2 && A.pool_tools(H.pool_create.accounts)[1].runtime=="claude" && H.calls.len()==1)\nA.pool_create_close()\nassert(H.page=="provider_accounts" && H.calls.len()==3 && H.calls[1].service=="hagency.accounts.list" && H.calls[2].service=="hagency.resources.list")'),
      # My Coding Agents: this computer's pools, each with its face, name, and tool · model, then New Pool.
      'agents_lists_pools':('H.account_inventory=inventory H.agents_pools={state:"ready" more:false rows:[{id:"resource_fox" framework:"codex" model:"gpt-5.6-sol" localName:{name:"Research" revision:2 avatar:"fox"}},{id:"a" framework:"octos" model:"kimi-k2"}]}','assert(has(A.t("MY CODING AGENTS","我的编码智能体")) && has("Codex · gpt-5.6-sol") && has("Octos · kimi-k2") && has("kimi-k2"))\nassert(!has(A.t("Reading coding agents…","正在读取编码智能体…")) && button("agents_all_pools")==nil && button("agents_new_pool").enabled && button("agents_face")==nil)\nbutton("agents_pool_open").on_click()\nassert(H.page=="resource_detail" && H.resource_id=="a")'),
      # A saved face is kept by its key; a pool without one wears the face its ID picks.
      'agents_pool_faces':('','let keys=A.pool_avatar_keys()\nassert(keys.len()==20 && keys[0]=="cat" && keys[2]=="fox" && keys[19]=="dino")\nassert(A.resource_face({id:"x" localName:{name:"" revision:1 avatar:"fox"}})==2 && A.resource_face({id:"a"})==97%20 && A.resource_face({id:"ab" localName:{name:"n" revision:1}})==(97+98)%20)\nassert(A.resource_face({id:"a" localName:{name:"" revision:1 avatar:"unicorn"}})==97%20 && A.resource_face({id:"资源"})<20)'),
      'agents_pools_loading':('H.account_inventory=inventory','assert(has(A.t("Reading coding agents…","正在读取编码智能体…")) && button("agents_pool_open")==nil && button("agents_new_pool").enabled)'),
      'agents_pools_unavailable':('H.account_inventory=inventory H.agents_pools={state:"error" rows:[] more:false}','assert(has(A.t("Coding agents unavailable. Refresh to try again.","编码智能体暂不可用，请刷新重试。")) && button("agents_pool_open")==nil && button("agents_new_pool").enabled)'),
      # With no pools yet, the list says so above New Pool.
      'agents_pools_empty':('H.account_inventory=inventory H.agents_pools={state:"ready" rows:[] more:false}','assert(has(A.t("No coding agents yet","还没有编码智能体")) && has(A.t("Create a pool, then publish it so Agents can request it.","新建资源池并发布后，Agent 就能申请使用。")) && button("agents_pool_open")==nil && button("agents_new_pool").enabled)'),
      'agents_lists_pools_not_empty':('H.account_inventory=inventory H.agents_pools={state:"ready" more:false rows:[{id:"a" framework:"octos" model:"kimi-k2"}]}','assert(!has(A.t("No coding agents yet","还没有编码智能体")) && button("agents_pool_open")!=nil)'),
      'agents_pools_more':('H.account_inventory=inventory H.agents_pools={state:"ready" more:true rows:[{id:"resource_fox" framework:"codex" model:"gpt-5.6-sol"}]} A.return_list=fn(page){H.page=page}','button("agents_all_pools").on_click()\nassert(H.page=="resources")'),
      # Opening the page reads one page of pools beside its accounts; a reply for an earlier visit is dropped.
      'agents_pools_read':('','A.open_accounts(nil)\nassert(H.calls.len()==2 && H.calls[1].service=="hagency.resources.list" && H.calls[1].args.after=="" && H.calls[1].args.limit==16 && H.agents_pools==nil)\nlet first=H.host_callback\nfirst({is_ok:true data:{resources:[{id:"resource_fox" framework:"codex" model:"m"}] nextAfter:"resource_fox"}})\nassert(H.agents_pools.state=="ready" && A.agents_pool_rows().len()==1 && A.agents_pools_more())\nA.open_accounts(nil)\nassert(H.agents_pools==nil && A.agents_pools_state()=="loading")\nfirst({is_ok:false error:"management_unavailable"})\nassert(H.agents_pools==nil)\nH.host_callback({is_ok:false error:"management_unavailable"})\nassert(A.agents_pools_state()=="error" && A.agents_pool_rows().len()==0 && !A.agents_pools_more())'),
      # A new pool keeps the name and face chosen in its form, saved once the pool exists.
      'new_pool_saves_name_and_face':('A.local_name=fn(row){let {localName=nil}=row return localName} H.pool_result=nil H.pool_name_note=nil','H.pool_name_after={rid:"resource_new" name:"" avatar:"dog"}\nA.pool_name_apply({resource:{id:"resource_new" model:"m" localName:{name:"" revision:0}}})\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.resources.rename" && H.calls[0].args.resourceId=="resource_new" && H.calls[0].args.expectedNameRevision==0 && H.calls[0].args.name=="" && H.calls[0].args.avatar=="dog" && H.pool_name_after==nil)\nH.pool_name_after={rid:"resource_new" name:"Research" avatar:"dog"}\nA.pool_name_apply({resource:{id:"resource_new" model:"m" localName:{name:"Research" revision:1 avatar:"dog"}}})\nassert(H.calls.len()==1 && H.pool_name_after==nil)\nH.pool_name_after={rid:"resource_new" name:"Research" avatar:nil}\nA.pool_name_apply({resource:{id:"resource_new" model:"m" localName:{name:"" revision:1}}})\nassert(H.calls.len()==2 && H.calls[1].args.name=="Research" && A.recipient_optional(H.calls[1].args,"avatar")==nil)\nH.pool_name_after={rid:"resource_other" name:"" avatar:"fox"}\nA.pool_name_apply({resource:{id:"resource_new" model:"m" localName:{name:"" revision:2}}})\nassert(H.calls.len()==2 && H.pool_name_after.rid=="resource_other")'),
      'new_pool_pending':('H.account_inventory=inventory inventory.accounts=[row,claude] H.command={service:"original"}','assert(!button("agents_new_pool").enabled)\nbutton("agents_new_pool").on_click()\nassert(H.page=="provider_accounts" && H.calls.len()==0)'),
      # With one coding agent and one sign-in, New Pool picks both.
      'new_pool_one_tool_picks_it':('H.account_inventory=inventory','button("agents_new_pool").on_click()\nH.host_callback({is_ok:true data:{accounts:[row]}})\nassert(H.pool_create.account.id=="account_original" && H.calls.len()==2 && H.calls[1].service=="hagency.accounts.get" && H.calls[1].args.id=="account_original")'),
      'new_pool_needs_a_sign_in':('H.account_inventory=inventory row.state="retired"','button("agents_new_pool").on_click()\nH.host_callback({is_ok:true data:{accounts:[row]}})\nassert(H.pool_create.accounts.len()==0 && H.pool_create.account==nil && H.calls.len()==1)'),
      'octos_is_a_distinct_local_profile':('H.account_inventory=inventory inventory.accounts=[octos]','let g=A.account_groups()\nassert(g.octos.len()==1 && g.local.len()==0 && g.unconfirmed.len()==0)\nassert(!has("OCTOS") && !has("Octos · coding") && button("octos_new_pool")==nil)'),
      'octos_pool_creation_selects_exact_profile':('H.account_inventory=inventory inventory.accounts=[octos]','button("agents_new_pool").on_click()\nassert(H.page=="pool_create" && H.calls[0].service=="hagency.accounts.list")\nH.host_callback({is_ok:true data:{accounts:[octos] nextAfter:nil}})\nassert(H.calls[1].service=="hagency.accounts.get" && H.calls[1].args.id==octos.id)\nH.host_callback({is_ok:true data:{protocol:"hagency-management-v1" account:octos resources:[]}})\nassert(H.calls[2].service=="hagency.accounts.models" && H.calls[2].args.accountId==octos.id)\nH.host_callback({is_ok:true data:{protocol:"hagency-management-v1" accountId:octos.id revision:octos.revision enrollmentReady:true provider:{runtime:"octos" connected:true models:[{id:"coding" model:"local-model" label:"coding · local-model" sharedReasoning:[nil] sharedDefaultReasoning:nil}]}}})\nassert(A.pool_create_ready() && A.pool_create_valid() && H.enrollment_draft.reasoning==nil)\nA.pool_create_preset(2000000)\nA.pool_create_submit()\nassert(H.calls.len()==4 && H.calls[3].service=="hagency.accounts.enroll" && H.calls[3].args.account.accountId==octos.id && H.calls[3].args.monthlyTokens==2000000 && H.calls[3].args.reasoning==nil)'),
      # Octos is one entry in New Pool's menu however many profiles it has; the form asks which profile.
      'octos_new_pool_asks_which_profile':('H.account_inventory=inventory inventory.accounts=[octos,octos_eval]','button("agents_new_pool").on_click()\nassert(H.page=="pool_create" && H.calls.len()==1 && H.calls[0].service=="hagency.accounts.list")\nH.host_callback({is_ok:true data:{accounts:[octos,octos_eval] nextAfter:nil}})\nassert(H.pool_create.runtime=="octos" && H.pool_create.account==nil && H.calls.len()==1)\nassert(A.pool_create_tool(H.pool_create).accounts.len()==2)'),
      'pool_create_reads_all_tool_pages':('H.account_inventory=inventory','A.pool_create_open()\nH.host_callback({is_ok:true data:{accounts:[row] nextAfter:row.id}})\nassert(H.calls.len()==2 && H.calls[1].service=="hagency.accounts.list" && H.calls[1].args.after==row.id && H.pool_create.accounts==nil)\nH.host_callback({is_ok:true data:{accounts:[octos] nextAfter:nil}})\nassert(H.pool_create.accounts.len()==2 && H.pool_create.accounts[1].id==octos.id)'),
      'pool_create_refuses_repeated_tool_pages':('H.account_inventory=inventory','A.pool_create_open()\nH.host_callback({is_ok:true data:{accounts:[row] nextAfter:row.id}})\nH.host_callback({is_ok:true data:{accounts:[row] nextAfter:nil}})\nassert(H.pool_create.accounts==nil && H.pool_create.error!="")'),
      'uncertain':('H.account_inventory=inventory row.identityKey=nil row.state="uncertain"','assert(has(A.t("Preparation outcome unknown","准备结果未确认")+" · "+A.account_readiness(row)+A.t(" · pools: 1"," · 已有 1 个资源池")))'),
      'retired':('H.account_inventory=inventory row.identityKey=nil row.state="retired"','assert(has(A.t("Retired","已停用")+" · "+A.account_readiness(row)+A.t(" · pools: 1"," · 已有 1 个资源池")))'),
      'linked':('H.account_inventory=inventory row.identityKey=nil row.kind="resource_binding" row.state="linked"','assert(has(A.t("Recorded resource association","已记录资源关联")+" · "+A.account_readiness(row)+A.t(" · pools: 1"," · 已有 1 个资源池")))'),
      'observed':('H.account_inventory=inventory row.readiness="subscription" row.resourceCount=0','assert(has(A.t("Subscription login observed","已检测到订阅登录")))'),
      'list_pagination':('H.account_inventory=inventory inventory.nextAfter="account_original"','A.open_accounts(nil)\nH.callback(inventory)\nassert(H.account_inventory==nil && H.calls.len()==3 && H.calls[2].service=="hagency.accounts.list" && H.calls[2].args.after=="account_original")'),
      'models_entry':('H.page="provider_account" H.account_detail=detail','button("account_models_check").on_click()\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.models" && H.calls[0].args.accountId=="account_original")\nassert(H.busy && H.account_models==nil)'),
      'models_empty':('H.page="provider_account" H.account_detail=detail H.account_models_attempted=true H.account_models={provider:{models:[]}}','assert(has(A.t("This account returned no available models.","此账号未返回可用模型。")))'),
      'models_need_setup':('H.page="provider_account" H.account_detail=detail H.account_models_attempted=true H.account_models={enrollmentReady:false provider:{models:[{label:"Original model" model:"original-model" sharedReasoning:["high"]}]}} A.dev_open=fn(page,from){H.page=page}', 'assert(!button("account_model_enroll").visible)\nassert(has(A.t("Finish device setup before enrolling resources from this account.","请先完成设备设置，再从此账号登记资源。")))\nbutton("account_device_setup").on_click()\nassert(H.page=="pool_device_setup")'),
      'models_can_enroll':('H.page="provider_account" H.account_detail=detail H.account_models_attempted=true H.account_models={accountId:row.id revision:row.revision enrollmentReady:true provider:{models:[{label:"Original model" model:"original-model" sharedReasoning:["high"] sharedDefaultReasoning:"high"}]}}', 'assert(button("account_model_enroll").visible)\nbutton("account_model_enroll").on_click()\nassert(H.page=="account_enrollment" && H.enrollment_draft.account.accountId==row.id && H.enrollment_draft.model.model=="original-model" && H.enrollment_draft.reasoning=="high")'),
      'models_visible':('H.page="provider_account" H.account_detail=detail H.account_models_attempted=true H.account_models={provider:{models:[{label:"Original model" model:"original-model" sharedReasoning:["high"]}]}}','assert(has("Original model") && has("original-model"))\nassert(has(A.t("Eligible model choice; resource setup is still required","可选模型；仍需完成资源接入")))'),
      'detail_retired':('H.page="provider_account" H.account_detail=detail row.state="retired"','assert(button("account_models_check")==nil)\nassert(has(A.t("Retired","已停用")))'),
      'detail_linked':('H.page="provider_account" H.account_detail=detail row.kind="resource_binding" row.state="linked"','assert(button("account_models_check")==nil)\nassert(has(A.t("Recorded resource association","已记录资源关联")))'),
      'detail':('H.page="provider_account" H.account_detail=detail','assert(has(A.t("Resource pools on this tool","此工具的资源池")))\nassert(has("Coding model"))\nbutton("account_resource").on_click()\nassert(H.page=="resource_detail" && H.resource_id=="resource_original")'),
      'detail_pagination':('H.page="provider_account" H.account_detail=detail detail.nextAfter="resource_original"','button("account_resources_next").on_click()\nassert(H.calls[0].service=="hagency.accounts.get" && H.calls[0].args.after=="resource_original" && H.calls[0].args.id=="account_original")'),
      'refresh':('H.page="provider_account" H.account_detail=detail','button("accounts_refresh").on_click()\nassert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.get" && H.account_detail==nil)'),
    }
    results=[]
    def run(name,code):
        path=a.output/(name+'.splash');path.write_text(code+'\ntrue\n');r=subprocess.run([str(a.vm.resolve()),'eval',str(path)],text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT);(a.output/(name+'.log')).write_text(r.stdout);results.append({'case':name,'passed':r.returncode==0})
    for lang in ['en','zh']:
        base=PREFIX+optional+helpers+fixture+('A.t=fn(en,zh){return zh}\n' if lang=='zh' else '')
        for name,(state,checks) in cases.items():
            tab='H.owner.accountTab="pools"\n' if name.startswith('models_') or name in {'detail','detail_pagination'} else ''
            run(name+'-'+lang,base+state+'\n'+tab+'let root=View{'+pages+'}\ncollect(root)\n'+checks)
        run('octos_pool_form_ready-'+lang,base+'''
H.page="pool_create" H.pool_create={epoch:1 account:octos accounts:[octos] error:"" models:{enrollmentReady:true provider:{models:[{id:"coding" model:"local-model" label:"coding · local-model" sharedReasoning:[nil] sharedDefaultReasoning:nil}]}} modelsError:"" loadingModels:false}
H.enrollment_draft={account:{accountId:octos.id expectedRevision:octos.revision} model:H.pool_create.models.provider.models[0] reasoning:nil tokens:"1000000" name:"coding"}
let root=View{'''+pool_page+'''}
collect(root)
assert(has("Octos") && !has("Octos · coding") && has("coding · local-model"))
assert(has(A.t("Models in one Octos profile share its monthly limit and its reasoning settings. Local models and custom endpoints are supported.","同一 Octos 配置中的模型共用每月上限和推理设置，支持本地模型和自定义端点。")))
assert(A.pool_create_ready() && A.pool_create_valid())
assert(button("pool_menu_tool").enabled && button("pool_menu_model").enabled && button("pool_menu_reasoning")==nil)
assert(button("pool_create_account")==nil && button("pool_create_model")==nil && button("pool_create_effort")==nil && button("pool_create_setup")==nil)
button("pool_menu_model").on_click()
assert(A.pool_menu_is("model"))
let menu_root=View{'''+pool_page+'''}
collect(menu_root)
assert(button("pool_create_model")!=nil && button("pool_create_model").enabled && button("pool_create_account")==nil && has("local-model"))
button("pool_create_model").on_click()
assert(A.pool_menu_is("") && H.enrollment_draft.model.model=="local-model")
''')
        run('octos_pool_existing-'+lang,base+'''
octos.resourceCount=1 H.page="pool_create" H.pool_create={epoch:1 account:octos accounts:[octos] error:"" models:{enrollmentReady:true provider:{models:[{id:"coding" model:"local-model" label:"coding · local-model" enrolled:true sharedReasoning:[nil] sharedDefaultReasoning:nil}]}} modelsError:"" loadingModels:false}
let root=View{'''+pool_page+'''}
collect(root)
assert(A.pool_create_duplicate() && !A.pool_create_ready() && !A.pool_create_valid())
assert(has(A.t("All configured models already have pools. Add another model in Octos to share it.","已为所有已配置模型创建资源池。请先在 Octos 中添加模型，再共享它。")))
assert(has(A.t("None available","没有可用的模型")) && has(A.t("Already has a pool","已有资源池")))
assert(!button("pool_menu_model").enabled && !button("pool_create_model").enabled && button("pool_create_setup")==nil)
''')
        run('octos_add_second_model_shared_limit-'+lang,base+'''
octos.resourceCount=1 H.account_inventory=inventory inventory.accounts=[octos]
let root=View{'''+pages+'''} collect(root)
button("agents_new_pool").on_click()
H.host_callback({is_ok:true data:{accounts:[octos] nextAfter:nil}})
H.host_callback({is_ok:true data:{protocol:"hagency-management-v1" account:octos resources:[{id:"first" model:"qwen"}]}})
H.host_callback({is_ok:true data:{protocol:"hagency-management-v1" accountId:octos.id revision:octos.revision enrollmentReady:true provider:{runtime:"octos" connected:true sharedQuota:1000 models:[
    {id:"qwen" model:"qwen" label:"local · qwen" enrolled:true sharedReasoning:[nil] sharedDefaultReasoning:nil},
    {id:"deepseek" model:"deepseek" label:"local · deepseek" enrolled:false sharedReasoning:[nil] sharedDefaultReasoning:nil}]}}})
assert(!A.pool_create_duplicate() && A.pool_create_ready() && H.enrollment_draft.model.model=="deepseek")
assert(H.enrollment_draft.tokens=="1000" && A.pool_create_quota()==1000 && A.pool_create_valid())
A.pool_create_model(H.pool_create.models.provider.models[0])
assert(H.enrollment_draft.model.model=="deepseek")
A.pool_create_preset(1001) assert(!A.pool_create_valid())
A.pool_create_preset(1000) A.pool_create_submit()
assert(H.calls[3].service=="hagency.accounts.enroll" && H.calls[3].args.model=="deepseek" && H.calls[3].args.monthlyTokens==1000)
''')
        # A Claude pool can be created with its Agents in containers, where
        # this computer offers them; the choice is sent only when it is made.
        claude_pool=base+'''
mod.widgets.HagencySwitchRow=base mod.widgets.HagencySwitch=base
let offered=A.t("Run Agents in containers","在容器中运行 Agent")
let pick={id:"open-model-a" model:"open-model-a" label:"Open model A" sharedReasoning:["medium","high"] sharedDefaultReasoning:"medium"}
H.page="pool_create" H.pool_create={epoch:1 account:claude accounts:[claude] error:"" models:{enrollmentReady:true provider:{models:[pick]}} modelsError:"" loadingModels:false}
H.enrollment_draft={account:{accountId:claude.id expectedRevision:claude.revision} model:pick models:[pick] reasoning:"medium" tokens:"1000000" sourceRequired:false source:nil name:"Open model A" named:false containers:false}
let asked=fn(args){let {containers=nil}=args return containers}
'''
        run('claude_pool_containers_not_offered-'+lang,claude_pool+'''
let root=View{'''+pool_page+'''}
collect(root)
assert(button("pool_create_containers")==nil && !has(offered))
assert(!A.pool_containers_offered(claude))
A.enroll_account()
assert(H.calls.len()==1 && H.calls[0].service=="hagency.accounts.enroll" && asked(H.calls[0].args)==nil)
''')
        run('claude_pool_containers_chosen-'+lang,claude_pool+'''
H.session={account:"@manager:test" features:[] poolContainers:true}
assert(A.pool_containers_offered(claude) && !A.pool_containers_offered(octos) && !A.pool_containers_offered(second) && !A.pool_containers_offered(nil))
let root=View{'''+pool_page+'''}
collect(root)
assert(has(offered) && button("pool_create_containers")!=nil && button("pool_create_containers").enabled)
assert(has(A.t("Off: this pool’s Agents run in this computer’s sandbox. Turn this on to run each one in its own container (Docker Desktop, OrbStack or Colima) that sees only its own folders.","关闭时，此资源池的 Agent 在这台电脑的沙盒中运行。开启后，每个 Agent 会在自己的容器（Docker Desktop、OrbStack 或 Colima）中运行，只能看到自己的文件夹。")))
A.enroll_account()
assert(H.calls.len()==1 && asked(H.calls[0].args)==nil)
button("pool_create_containers").on_click()
assert(H.enrollment_draft.containers==true && A.pool_containers_chosen(H.enrollment_draft))
A.enroll_account()
assert(H.calls.len()==2 && H.calls[1].service=="hagency.accounts.enroll" && H.calls[1].args.containers==true)
assert(H.calls[1].args.model=="open-model-a" && H.calls[1].args.monthlyTokens==1000000 && H.calls[1].args.account.accountId==claude.id)
button("pool_create_containers").on_click()
assert(H.enrollment_draft.containers==false)
H.command={service:"hagency.accounts.enroll"} button("pool_create_containers").on_click()
assert(H.enrollment_draft.containers==false)
''')
        run('claude_pool_containers_chosen_page-'+lang,claude_pool+'''
H.session={account:"@manager:test" features:[] poolContainers:true} H.enrollment_draft.containers=true
let root=View{'''+pool_page+'''}
collect(root)
assert(has(A.t("Each Agent of this pool runs in its own container and sees only its own folders. Until containers are ready on this computer its Agents do not start; they never fall back to the sandbox. You can change this later on the Hosting dashboard.","此资源池的每个 Agent 都在自己的容器中运行，只能看到自己的文件夹。这台电脑的容器就绪之前，Agent 不会启动，也不会改用沙盒。之后可在托管控制台更改。")))
''')
        # The tool, model and reasoning are rows whose values open menus under
        # them: one at a time, closed by a second tap or a choice.
        run('pool_menus_open_one_at_a_time-'+lang,claude_pool+'''
let root=View{'''+pool_page+'''}
collect(root)
assert(has("Claude Code") && has("Open model A") && has("medium"))
assert(has(A.t("Higher reasoning thinks longer and uses more of the pool.","推理强度越高，思考越久，也更耗额度。")))
assert(button("pool_create_account")==nil && button("pool_create_model")==nil && button("pool_create_effort")==nil)
button("pool_menu_tool").on_click()
assert(A.pool_menu_is("tool"))
button("pool_menu_model").on_click()
assert(A.pool_menu_is("model") && !A.pool_menu_is("tool"))
button("pool_menu_model").on_click()
assert(A.pool_menu_is(""))
button("pool_menu_tool").on_click()
let tools=View{'''+pool_page+'''}
collect(tools)
button("pool_create_tool").on_click()
assert(A.pool_menu_is("") && H.calls.len()==0 && H.enrollment_draft.model.model=="open-model-a")
button("pool_menu_reasoning").on_click()
assert(A.pool_menu_is("reasoning"))
let efforts=View{'''+pool_page+'''}
collect(efforts)
assert(button("pool_create_effort")!=nil && has("high"))
button("pool_create_effort").on_click()
assert(H.enrollment_draft.reasoning=="high" && A.pool_menu_is(""))
H.command={service:"hagency.accounts.enroll"}
button("pool_menu_tool").on_click()
assert(A.pool_menu_is(""))
''')
        # The avatar is a row like the others: its menu shows all twenty
        # faces, and a tap picks one and closes it. Until one is picked, a new
        # pool wears the face as many along as there are pools.
        run('pool_avatar_menu-'+lang,claude_pool+'''
let root=View{'''+pool_page+'''}
collect(root)
assert(has(A.t("NAME AND AVATAR","名称和头像")) && button("pool_menu_avatar").enabled && button("pool_create_avatar")==nil)
let order=[] for five in A.pool_avatar_groups() {assert(five.len()==5) for face in five {order.push(face)}}
let k=0 while k<20 {assert(order[k]==k) k+=1}
assert(order.len()==20 && A.pool_avatar(H.pool_create)==1 && A.pool_avatar(nil)==0)
button("pool_menu_avatar").on_click()
assert(A.pool_menu_is("avatar"))
let faces=View{'''+pool_page+'''}
collect(faces)
assert(button("pool_create_avatar")!=nil && button("pool_create_avatar").enabled)
// button() finds the last face: the twentieth.
button("pool_create_avatar").on_click()
assert(H.pool_create.avatar==19 && A.pool_avatar(H.pool_create)==19 && A.pool_menu_is(""))
button("pool_menu_model").on_click()
assert(A.pool_menu_is("model") && H.pool_create.avatar==19)
H.command={service:"hagency.accounts.enroll"} A.pool_menu_close() button("pool_menu_avatar").on_click()
assert(A.pool_menu_is(""))
A.pool_menu_avatar(3)
assert(H.pool_create.avatar==19)
''')
        run('pool_tool_menu_open_until_a_tool_is_chosen-'+lang,claude_pool+'''
H.pool_create.account=nil H.pool_create.accounts=[claude,octos] H.pool_create.models=nil H.enrollment_draft=nil
let root=View{'''+pool_page+'''}
collect(root)
assert(has(A.t("Choose","请选择")) && has("Claude Code") && has("Octos") && !has("Octos · coding"))
assert(!button("pool_menu_tool").enabled && button("pool_menu_model")==nil && button("pool_create_tool")!=nil && button("pool_create_account")==nil)
// The rest of the sheet shows from the start and waits for a tool.
assert(has(A.t("Choose a coding agent first","先选编码智能体")) && has(A.t("NAME AND AVATAR","名称和头像")) && has(A.t("MONTHLY MAXIMUM","每月上限")))
assert(button("pool_create_name")==nil && button("pool_create_tokens")==nil && !button("pool_create_preset").enabled && button("pool_menu_avatar").enabled)
assert(has(A.t("WHAT THESE WORDS MEAN","这些词是什么意思")) && has(A.t("Monthly maximum","每月上限")) && has("1 M") && has(A.t("Publish","发布")))
// button() finds the last word's row: Publish.
button("pool_create_glossary_row").on_click()
assert(H.glossary_open=="publish")
button("pool_create_tool").on_click()
assert(H.pool_create.account.id==octos.id && A.pool_menu_is("") && H.calls.len()==1 && H.calls[0].service=="hagency.accounts.get")
''')
        # Each tool is listed once. A tool with several profiles gets a row
        # under it that asks which; the model waits for that choice.
        run('pool_profile_row_asks_which_octos_profile-'+lang,claude_pool+'''
H.pool_create.account=nil H.pool_create.runtime=nil H.pool_create.accounts=[claude,octos,octos_eval] H.pool_create.models=nil H.enrollment_draft=nil
let root=View{'''+pool_page+'''}
collect(root)
assert(has("Claude Code") && has("Octos") && !has("Octos · coding") && !has("eval-kimi"))
assert(has("2"+A.t(" profiles"," 个配置")+A.t(" · pools: "," · 已有 ")+1+A.t(""," 个资源池")))
assert(button("pool_menu_profile")==nil && button("pool_create_account")==nil)
button("pool_create_tool").on_click()
assert(H.pool_create.runtime=="octos" && H.pool_create.account==nil && H.calls.len()==0)
let profiles=View{'''+pool_page+'''}
collect(profiles)
assert(has(A.t("Profile","配置")) && has("coding") && has("eval-kimi") && has(A.t("Choose a profile first","先选配置")))
assert(has(A.t("Pools: ","已有 ")+1+A.t(""," 个资源池")) && has(A.t("No pools yet","还没有资源池")))
assert(!button("pool_menu_profile").enabled && button("pool_create_account")!=nil)
button("pool_create_account").on_click()
assert(H.pool_create.account.id==octos_eval.id && A.pool_menu_is("") && H.calls.len()==1 && H.calls[0].service=="hagency.accounts.get" && H.calls[0].args.id==octos_eval.id)
H.host_callback({is_ok:false error:"management_not_found"})
let chosen=View{'''+pool_page+'''}
collect(chosen)
assert(button("pool_menu_profile").enabled && A.pool_profile_name(H.pool_create.account)=="eval-kimi")
// Another tool drops the profile and picks that tool's one sign-in.
A.pool_menu_tool(A.pool_tools(H.pool_create.accounts)[0])
assert(H.pool_create.runtime=="claude" && H.pool_create.account.id==claude.id && H.calls.len()==2 && H.calls[1].args.id==claude.id)
''')
        run('pool_containers_result_notes-'+lang,base+'''
H.pool_saved={rid:"resource_new" at:"top" tone:"running" text:"Created."}
A.pool_containers_noted({resourceId:"resource_new"})
assert(H.pool_saved.text=="Created." && H.pool_saved.tone=="running")
A.pool_containers_noted({resourceId:"resource_new" containers:"preparing"})
assert(H.pool_saved.tone=="running" && H.pool_saved.rid=="resource_new" && H.pool_saved.at=="top")
assert(H.pool_saved.text=="Created."+A.pool_containers_note("preparing") && A.pool_containers_note("preparing")!="")
for word in ["no_runtime","unsaved"]{
 H.pool_saved={rid:"resource_new" at:"top" tone:"running" text:"Created."}
 A.pool_containers_noted({resourceId:"resource_new" containers:word})
 assert(H.pool_saved.tone=="attention" && H.pool_saved.text=="Created."+A.pool_containers_note(word) && A.pool_containers_note(word)!="")
}
assert(A.pool_containers_note("other")=="")
H.pool_saved=nil
A.pool_containers_noted({resourceId:"resource_new" containers:"preparing"})
assert(H.pool_saved==nil)
A.pool_containers_recovered({resourceId:"resource_r"})
assert(H.pool_saved==nil)
A.pool_containers_recovered({resourceId:"resource_r" containers:"no_runtime"})
assert(H.pool_saved.rid=="resource_r" && H.pool_saved.at=="top" && H.pool_saved.tone=="attention" && H.pool_saved.text!="")
A.pool_containers_recovered({resourceId:"resource_r" containers:"preparing"})
assert(H.pool_saved.tone=="running")
''')
        switch_base=PREFIX+'H.rendered_name=""\nlet ui={pool_create_name:{set_text:fn(value){H.rendered_name=value}}}\n'+optional+helpers+fixture+('A.t=fn(en,zh){return zh}\n' if lang=='zh' else '')
        run('octos_model_switch_updates_visible_default_name-'+lang,switch_base+'''
let one={model:"deepseek" label:"local · deepseek" enrolled:false sharedReasoning:[nil] sharedDefaultReasoning:nil}
let two={model:"llama" label:"local · llama" enrolled:false sharedReasoning:[nil] sharedDefaultReasoning:nil}
H.page="pool_create" H.pool_create={account:octos models:{enrollmentReady:true provider:{models:[one,two]}}}
H.enrollment_draft={account:{accountId:octos.id} model:one models:[one,two] reasoning:nil tokens:"1000" name:one.label named:false}
A.pool_create_model(two)
assert(H.enrollment_draft.model.model=="llama" && H.enrollment_draft.name==two.label && H.rendered_name==two.label)
H.enrollment_draft.name="Custom" H.enrollment_draft.named=true
A.pool_create_model(one)
assert(H.enrollment_draft.model.model=="deepseek" && H.enrollment_draft.name=="Custom" && H.rendered_name==two.label)
''')
        # Past six models from several providers, the model menu lists the
        # default and chosen models, then each provider, which opens its own.
        run('octos_models_grouped_by_provider-'+lang,switch_base+'''
let row=fn(id,family,enrolled){return {id:id model:id label:family+" · "+id family:family enrolled:enrolled sharedReasoning:[nil] sharedDefaultReasoning:nil}}
let ms=[row("kimi-k3.1-pro","moonshot",false) row("kimi-k3.1","moonshot",false) row("deepseek-v4","deepseek",true) row("deepseek-v4-flash","deepseek",false) row("glm-5.3","zai",false) row("glm-5.3-flash","zai",false) row("qwen3-coder","local",false)]
ms[0].default=true
H.page="pool_create" H.pool_create={epoch:1 account:octos accounts:[octos] error:"" models:{enrollmentReady:true provider:{models:ms}} modelsError:"" loadingModels:false}
H.enrollment_draft={account:{accountId:octos.id expectedRevision:octos.revision} model:ms[4] models:ms reasoning:nil tokens:"1000" name:ms[4].label named:false}
let root=View{'''+pool_page+'''}
collect(root)
assert(has("glm-5.3") && has("Z") && button("pool_create_model")==nil)
let rows=A.pool_model_menu(ms,H.enrollment_draft.model)
assert(rows.len()==7 && rows[0].model.model=="kimi-k3.1-pro" && rows[1].model.model=="glm-5.3" && rows[2].kind=="divider")
assert(rows[0].mark=="K" && rows[0].note=="Kimi" && rows[1].note=="GLM")
assert(rows[3].kind=="family" && rows[3].family=="moonshot" && rows[3].mark=="K" && rows[3].note==A.t("2 models","2 个模型"))
assert(rows[4].family=="deepseek" && rows[5].family=="zai" && rows[5].note==A.t("2 models","2 个模型"))
assert(rows[6].family=="local" && rows[6].mark=="" && A.pool_family_name("local")==A.t("On this computer","本机模型"))
button("pool_menu_model").on_click()
let top=View{'''+pool_page+'''}
collect(top)
assert(button("pool_menu_family")!=nil && button("pool_menu_back")==nil && has("Kimi") && has("DeepSeek"))
A.pool_menu_provider("deepseek")
let inner=View{'''+pool_page+'''}
collect(inner)
assert(button("pool_menu_back")!=nil)
let deep=A.pool_model_menu(ms,H.enrollment_draft.model)
assert(deep.len()==4 && deep[0].kind=="back" && deep[1].kind=="divider")
assert(!deep[2].usable && deep[2].note==A.t("Already has a pool","已有资源池") && deep[3].usable && deep[3].note=="")
button("pool_create_model").on_click()
assert(H.enrollment_draft.model.model=="deepseek-v4-flash" && A.pool_menu_is("") && A.pool_menu_family()==nil)
assert(H.rendered_name=="deepseek · deepseek-v4-flash")
let few=[ms[0] ms[2] ms[4]]
let flat=A.pool_model_menu(few,ms[0])
assert(flat.len()==3 && flat[0].kind=="model" && flat[1].note==A.t("Already has a pool","已有资源池") && flat[2].note=="GLM")
assert(A.pool_model_menu([ms[0] ms[1] ms[0] ms[1] ms[0] ms[1] ms[0]],nil).len()==7)
''')
        for name,checks in {
          'late_list':'A.open_accounts(nil)\nH.page="overview"\nH.callback(inventory)\nassert(H.account_inventory==nil)',
          'late_detail':'A.open_account("account_original",nil)\nH.account_id="other"\nH.callback(detail)\nassert(H.account_detail==nil)',
          'wrong_account':'A.open_account("account_original",nil)\ndetail.account.id="other"\nH.callback(detail)\nassert(H.account_detail==nil && H.notice!="")',
          'busy_guard':'H.busy=true\nA.open_accounts(nil)\nA.open_account("account_original",nil)\nassert(H.calls.len()==0)',
          'same_result':'A.open_account("account_original",nil)\nH.callback(detail)\nassert(H.account_detail.account.id=="account_original")',
        }.items():run(name+'-'+lang,base+checks)
        run('saved_enrollment_recovery-'+lang,base+recovery+'''
A.personal_config_operation=fn(operation){return false}
A.is_template_operation=fn(operation){return false}
A.is_graph_operation=fn(operation){return false}
A.is_task_operation=fn(operation){return false}
H.command={commandId:"original-command"}
H.enrollment_draft={model:"draft"}
A.recover_native({commandId:"original-command" operation:"enroll_account_resource" input:{}})
assert(H.calls.len()==1 && H.calls[0].service=="hagency.intent.retry" && H.calls[0].args.commandId=="original-command")
H.callback({operation:"enroll_account_resource" data:{resourceId:"confirmed-resource"}})
assert(H.command==nil && H.enrollment_draft==nil)
assert(H.page=="resource_detail" && H.resource_id=="confirmed-resource")
assert(H.ack=="original-command")
''')
    (a.output/'report.json').write_text(json.dumps(results,indent=2)+'\n');print(json.dumps({'passed':sum(r['passed'] for r in results),'total':len(results)}));raise SystemExit(not all(r['passed'] for r in results))

if __name__=='__main__':main()
