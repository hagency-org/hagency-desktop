#!/usr/bin/env python3
"""The owner's Agent requests and Pools lists, and an applicant's My Agents and
Resource Pools: their lists, search and order, read over every page, drawn as the
pages draw them."""
import argparse
import json
import subprocess
from pathlib import Path
from check_full_bundle import APP, fixture

CHECKS = r'''
A.redraw=fn(){} A.save=fn(){return true}
// The native window's views the app updates in place; drawing them is not checked here.
let ui={navigation:{render:fn(){}}}
let calls=[]
host.request=fn(service,args,done){calls.push({service:service args:args done:done})}
H.ready=true H.restored=true H.busy=false H.command=nil H.entry_role="owner" H.entry_choosing=false
H.session={account:"@owner:test" device:"device" canAdmitResources:false features:["resource-pool-agents-v1"]}
let texts=[]
let collect=fn(value){
    if !value.is_object(){return}
    let {text=""}=value
    if text != "" {texts.push(text)}
    for i key child in value {collect(child)}
}
let has=fn(text){for value in texts {if value == text {return true}} return false}
let at=fn(text){for i value in texts {if value == text {return i}} return -1}
let find=fn(value,id){
    if !value.is_object(){return nil}
    for i key child in value {
        if key.to_string() == id {return child}
        let found=find(child,id)
        if found != nil {return found}
    }
    return nil
}
// The two pages' own source is drawn here (main() puts it in place of the markers).
let t_draw=fn(){texts.clear() let t_root=View{@@REQUESTS@@} collect(t_root) return t_root}
let t_draw_pools=fn(){texts.clear() let t_root=View{@@POOLS@@} collect(t_root) return t_root}
let t_draw_applicant=fn(){texts.clear() let t_root=View{@@APPLICANT@@} collect(t_root) return t_root}
let t_req=fn(id,state,at_ms,name,who,label){return {id:id state:state createdAtMs:at_ms definition:{name:name} managerMxid:who poolId:"pool_1" poolLabel:label
    resourceOwnerMxid:"@owner:test" requestedTokens:1000000 canDecide:state=="pending_approval" canStopSupply:state=="approved"
    reservationState:nil blockingReason:nil runtimeState:nil membershipState:"matrix_verified" assignmentId:nil agentId:"agent_"+id}}
let t_res=fn(id,model){return {id:id model:model framework:"codex" capabilities:["coding"] budget:{remainingTokens:1000000 reserved:0 pool:{ceiling:2000000 period:"monthly"}} usage:{spent:nil}}}
let t_seven=[
    t_req("r1","pending_approval",1000,"Alpha Bot","@alice:test","Pool Alpha"),
    t_req("r2","approved",3000,"Beta Bot","@bob:test","Pool Beta"),
    t_req("r3","cancelled",2000,"Gamma Bot","@carol:test","Pool Alpha"),
    t_req("r4","revoked",5000,"Delta Bot","@alice:test","Pool Beta"),
    t_req("r5","expired",4000,"Echo Bot","@dave:test","Pool Alpha"),
    t_req("r6","rejected",6000,"Foxtrot Bot","@erin:test","Pool Beta"),
    t_req("r7","pending_approval",7000,"Golf Bot","@bob:test","Pool Alpha")
]

// Requests: which list each is on, counted; New newest first, then oldest first.
H.page="inbox" H.owner.poolId="" H.owner.poolLabel="" H.pool_meta=nil
let t_r=H.reqs
t_r.filter="pending" t_r.order="new" t_r.query="" t_r.draft="" t_r.state="ready" t_r.next=nil t_r.confirm=nil t_r.result=nil t_r.hint="" t_r.items=t_seven
let t_v=A.reqs_view()
assert(t_v.counts.all==7 && t_v.counts.pending==2 && t_v.counts.using==1 && t_v.counts.removed==2 && t_v.counts.expired==1)
assert(t_v.rows.len()==2 && t_v.rows[0].id=="r7" && t_v.rows[1].id=="r1")
t_r.order="old" t_v=A.reqs_view()
assert(t_v.rows[0].id=="r1" && t_v.rows[1].id=="r7")
// Removed: what applicants removed and what the owner stopped.
t_r.filter="removed" t_v=A.reqs_view()
assert(t_v.rows.len()==2 && t_v.rows[0].id=="r3" && t_v.rows[1].id=="r4")
t_r.order="new" t_v=A.reqs_view()
assert(t_v.rows[0].id=="r4" && t_v.rows[1].id=="r3")
t_r.filter="using" t_v=A.reqs_view() assert(t_v.rows.len()==1 && t_v.rows[0].id=="r2")
t_r.filter="expired" t_v=A.reqs_view() assert(t_v.rows.len()==1 && t_v.rows[0].id=="r5")
// A declined request is only on All.
t_r.filter="all" t_v=A.reqs_view()
assert(t_v.rows.len()==7 && t_v.rows[0].id=="r7" && t_v.rows[1].id=="r6" && t_v.rows[6].id=="r1")
// Search: the Agent's name, who asked and the pool, without regard to case; counts follow it.
A.reqs_search("  golf ") assert(t_r.query=="golf" && t_r.draft=="  golf ")
t_v=A.reqs_view() assert(t_v.rows.len()==1 && t_v.rows[0].id=="r7" && t_v.counts.all==1 && t_v.counts.pending==1 && t_v.counts.removed==0)
A.reqs_search("POOL BETA") t_v=A.reqs_view() assert(t_v.counts.all==3 && t_v.counts.using==1 && t_v.counts.removed==1)
A.reqs_search("Alice") t_v=A.reqs_view() assert(t_v.counts.all==2 && t_v.rows[0].id=="r4" && t_v.rows[1].id=="r1")
A.reqs_search("")

// The page: search, a compact filter dropdown showing the active list & count, and the order beside the first label.
t_r.filter="pending" t_r.order="new"
let t_page=t_draw()
assert(has(A.t("Filter","筛选")) && has(A.t("New 2","新申请 2")) && !has(A.t("FILTER LIST","筛选列表")) && find(t_page,"reqs_tip_open")!=nil)
assert(has(A.t("NEEDS YOUR DECISION · 2","需要你决定 · 2")) && has(A.t("Newest first","最新在前")))
assert(has("Golf Bot") && has("Alpha Bot") && !has("Beta Bot") && at("Golf Bot")<at("Alpha Bot"))
assert(find(t_page,"reqs_search")!=nil && find(t_page,"reqs_search_clear")==nil)
// Opening the filter dropdown lists every filter with its count and description; pressing it
// again, pressing outside it, or picking a filter closes it.
find(t_page,"reqs_tip_open").on_click() assert(A.list_tip_is("requests"))
t_page=t_draw()
assert(has(A.t("FILTER LIST","筛选列表")) && has(A.t("All 7","全部 7")) && has(A.t("New 2","新申请 2")) && has(A.t("In Use 1","使用中 1")) && has(A.t("Removed 2","已移除 2")) && has(A.t("Expired 1","已过期 1")) && has(A.t("Waiting for you to approve or decline.","等你批准或拒绝。")))
find(t_page,"reqs_tip_open").on_click() assert(A.list_tip_is(""))
A.list_tip("requests") find(t_page,"reqs_tip").on_toggle(false) assert(A.list_tip_is(""))
t_page=t_draw() assert(!has(A.t("FILTER LIST","筛选列表")))
find(t_page,"reqs_order").on_click() assert(t_r.order=="old")
t_page=t_draw() assert(has(A.t("Oldest first","最早在前")) && at("Alpha Bot")<at("Golf Bot"))
find(t_page,"reqs_tip_open").on_click() t_page=t_draw()
find(t_page,"owner_removed").on_click() assert(t_r.filter=="removed" && A.list_tip_is(""))
t_page=t_draw()
assert(has(A.t("REMOVED · 2","已移除 · 2")) && has("Gamma Bot") && has("Delta Bot") && !has("Golf Bot") && find(t_page,"reqs_order")!=nil)
// Typing keeps the draft without drawing; Return or Search applies it.
find(t_page,"reqs_search").on_change("delta")
assert(t_r.draft=="delta" && t_r.query=="")
find(t_page,"reqs_search").on_return("delta")
assert(t_r.query=="delta")
t_page=t_draw()
assert(has("Delta Bot") && !has("Gamma Bot") && find(t_page,"reqs_search_clear")!=nil && find(t_page,"reqs_order")==nil)
// Nothing on a list matches: say so, and clear the search, then show All.
find(t_page,"reqs_tip_open").on_click() t_page=t_draw()
find(t_page,"owner_expired").on_click()
t_page=t_draw()
assert(has(A.t("No requests match “delta”","没有找到“delta”")) && find(t_page,"reqs_tip_open")!=nil)
find(t_page,"requests_none_reset").on_click()
assert(t_r.query=="" && t_r.draft=="" && t_r.filter=="expired")
t_r.items=[t_seven[0],t_seven[1]]
t_page=t_draw()
assert(has(A.t("Nothing expired","没有已过期的申请")) && has(A.t("Show All Requests","显示全部申请")))
find(t_page,"requests_none_reset").on_click()
assert(t_r.filter=="all")
// No requests at all: no search or filter menu, the same empty page as before.
t_r.items=[] t_r.filter="pending"
t_page=t_draw()
assert(find(t_page,"reqs_search")==nil && find(t_page,"reqs_tip_open")==nil && has(A.t("Nothing to review","没有等你审批的申请")))
// "Stop Some Agents" keeps its own view, without the filter menu.
H.page="pool_requests" t_r.hint="stop" t_r.pool="pool_1" t_r.label="Pool Alpha" t_r.items=t_seven
t_page=t_draw()
assert(find(t_page,"reqs_search")==nil && find(t_page,"reqs_tip_open")==nil)
H.page="inbox" t_r.hint="" t_r.pool="" t_r.label=""

// Every page is read, sixteen at a time, without the server's filter; Show More continues.
calls.clear()
t_r.filter="pending"
A.reqs_load(nil)
assert(calls.len()==1 && calls[0].service=="hagency.pools.agents.list" && calls[0].args.needsMyAction==false && calls[0].args.after==nil && t_r.items==nil)
for i in 16 {calls[i].done({is_ok:true data:{items:[t_req("p"+i,"approved",i,"Agent "+i,"@x:test","Pool")] nextAfter:"c"+i}})}
assert(calls.len()==16 && calls[15].args.after=="c14" && t_r.items.len()==16 && t_r.next=="c15" && t_r.state=="ready")
A.reqs_load(t_r.next)
assert(calls.len()==17 && calls[16].args.after=="c15" && t_r.items.len()==16)
calls[16].done({is_ok:true data:{items:[t_req("last","pending_approval",99,"Last","@x:test","Pool")] nextAfter:nil}})
assert(t_r.items.len()==17 && t_r.next==nil && t_r.items[16].id=="last")
// A complete list of every pool's requests is what the tab badge counts.
assert(H.tab_requests==1)
// The automatic read replaces a list that fits on one page, and reads a longer one again behind it.
calls.clear() t_r.items=[t_seven[1]] t_r.state="ready" t_r.next=nil
let t_plan=A.web_refresh_plan()
assert(t_plan.service=="hagency.pools.agents.list" && t_plan.args.needsMyAction==false)
t_plan.done({items:[t_seven[0],t_seven[1]] nextAfter:nil})
assert(t_r.items.len()==2 && calls.len()==0)
t_plan.done({items:[t_seven[0]] nextAfter:"more"})
assert(t_r.items.len()==2 && calls.len()==1 && calls[0].args.after==nil && calls[0].args.needsMyAction==false)
calls[0].done({is_ok:true data:{items:t_seven nextAfter:nil}})
assert(t_r.items.len()==7 && t_r.state=="ready")

// Back returns to the same list, order and search.
calls.clear()
t_r.filter="removed" t_r.order="old" t_r.query="bob" t_r.draft="bob"
let t_e=A.nav_entry()
assert(t_e.c=="removed" && t_e.o=="old" && t_e.q=="bob")
t_r.filter="pending" t_r.order="new" t_r.query="" t_r.draft=""
A.nav_reopen(t_e)
assert(t_r.filter=="removed" && t_r.order=="old" && t_r.query=="bob" && t_r.draft=="bob")
// Back read the list again; that read is left unanswered here.
let t_read={n:0} for t_call in calls {if t_call.service=="hagency.pools.agents.list" && t_call.args.needsMyAction==false {t_read.n=t_read.n+1}}
assert(H.busy && t_read.n==1)
H.busy=false
// Opened to see what waits: New, without an earlier search.
A.owner_requests(nil)
assert(t_r.filter=="pending" && t_r.query=="" && t_r.draft=="" && t_r.order=="old")
H.busy=false calls.clear()

// Pools: which list a pool is on, from the row the page already reads.
let t_row=A.pool_row
A.pool_row=fn(x){return {status:{key:x.k} lapsed:x.lapsed}}
assert(A.pool_kind({k:"" lapsed:false})=="")
assert(A.pool_kind({k:"month" lapsed:true})=="expired")
for key in ["published","low","over","full"] {assert(A.pool_kind({k:key lapsed:false})=="published")}
for key in ["unpublished","draft","pending"] {assert(A.pool_kind({k:key lapsed:false})=="new")}
assert(A.pool_kind({k:"month" lapsed:false})=="other")
A.pool_row=t_row
let t_kind=A.pool_kind
A.pool_kind=fn(x){return x.kind}
H.pool_meta={epoch:0 conns:[] connsError:false grants:[] grantsError:false requests:nil counts:[] now:nil board:nil boardState:"ready"}
H.resources=[{id:"a" model:"gpt-5" kind:"published"},{id:"b" model:"claude-opus" kind:"new"},{id:"c" model:"Zeta-model" kind:"expired"},{id:"d" model:"alpha" kind:"published" localName:{name:"Alpha Team"}}]
let t_pl=H.pool_list
t_pl.filter="all" t_pl.order="az" t_pl.query="" t_pl.draft=""
let t_pv=A.pool_list_view()
assert(t_pv.known && t_pv.counts.all==4 && t_pv.counts.fresh==1 && t_pv.counts.published==2 && t_pv.counts.expired==1)
// By name, A–Z without regard to case: its local name, else its model.
assert(t_pv.rows[0].id=="d" && t_pv.rows[1].id=="b" && t_pv.rows[2].id=="a" && t_pv.rows[3].id=="c")
A.pool_list_order_flip() t_pv=A.pool_list_view()
assert(t_pl.order=="za" && t_pv.rows[0].id=="c" && t_pv.rows[3].id=="d")
A.pool_list_filter("published") t_pv=A.pool_list_view()
assert(t_pv.rows.len()==2 && t_pv.rows[0].id=="a" && t_pv.rows[1].id=="d")
// Search: name and model; counts follow it.
A.pool_list_search(" GPT") t_pv=A.pool_list_view()
assert(t_pl.query=="GPT" && t_pv.rows.len()==1 && t_pv.counts.all==1 && t_pv.counts.published==1 && t_pv.counts.fresh==0)
A.pool_list_search("team") t_pv=A.pool_list_view() assert(t_pv.rows.len()==1 && t_pv.rows[0].id=="d")
A.pool_list_filter("new") t_pv=A.pool_list_view() assert(t_pv.rows.len()==0 && A.pool_list_none(t_pv).title==A.t("No pools match “team”","没有找到“team”"))
A.pool_list_reset() assert(t_pl.query=="" && t_pl.filter=="new")
A.pool_list_reset() assert(t_pl.filter=="all")
// Until each pool's state is read, only All is counted.
H.pool_meta.grants=nil t_pv=A.pool_list_view()
assert(!t_pv.known && A.pool_list_text("new",t_pv)==A.t("New","新建") && A.pool_list_text("all",t_pv)==A.t("All 4","全部 4"))
A.pool_kind=t_kind

// The Pools page: search, compact filter dropdown, and the order beside the list's label.
H.page="resources" H.owner.poolsReady=true H.owner.accountId="" H.owner.accountLabel="" H.resource_after=nil H.notice="" H.pool_list_result=nil
H.pool_meta={epoch:0 conns:[] connsError:false grants:[] grantsError:false requests:nil counts:[] now:nil board:nil boardState:"ready"}
H.resources=[t_res("res_bbbbbbbb","beta-model"),t_res("res_aaaaaaaa","alpha-model")]
t_pl.filter="all" t_pl.order="az" t_pl.query="" t_pl.draft=""
let t_pools=t_draw_pools()
assert(has(A.t("Filter","筛选")) && has(A.t("All 2","全部 2")) && !has(A.t("FILTER LIST","筛选列表")) && find(t_pools,"pool_list_tip_open")!=nil)
assert(has(A.t("ALL POOLS · 2","全部资源池 · 2")) && has(A.t("Name A–Z","名称 A–Z")))
assert(at("alpha-model")>=0 && at("alpha-model")<at("beta-model"))
find(t_pools,"pool_list_tip_open").on_click() assert(A.list_tip_is("pools"))
t_pools=t_draw_pools()
assert(has(A.t("FILTER LIST","筛选列表")) && has(A.t("All 2","全部 2")) && has(A.t("New 2","新建 2")) && has(A.t("Published 0","已发布 0")) && has(A.t("Expired 0","已过期 0")))
find(t_pools,"pool_list_tip_open").on_click() assert(A.list_tip_is(""))
t_pools=t_draw_pools()
find(t_pools,"pool_list_order").on_click()
t_pools=t_draw_pools() assert(has(A.t("Name Z–A","名称 Z–A")) && at("beta-model")<at("alpha-model"))
find(t_pools,"pool_list_tip_open").on_click() t_pools=t_draw_pools()
find(t_pools,"pool_list_published").on_click() assert(t_pl.filter=="published" && A.list_tip_is(""))
t_pools=t_draw_pools()
assert(has(A.t("No published pools","没有已发布的资源池")) && !has("alpha-model"))
find(t_pools,"pool_list_reset").on_click() assert(t_pl.filter=="all")
find(t_pools,"pool_search").on_change("ALPHA") assert(t_pl.draft=="ALPHA" && t_pl.query=="")
find(t_pools,"pool_search_go").on_click() assert(t_pl.query=="ALPHA")
t_pools=t_draw_pools() assert(has("alpha-model") && !has("beta-model") && find(t_pools,"pool_search_clear")!=nil && has(A.t("ALL POOLS · 1","全部资源池 · 1")))
find(t_pools,"pool_search_clear").on_click() assert(t_pl.query=="" && t_pl.draft=="")
// Back returns to the same pools list.
t_pl.filter="new" t_pl.order="za" t_pl.query="alpha" t_pl.draft="alpha"
let t_pe=A.nav_entry()
assert(t_pe.c=="new" && t_pe.o=="za" && t_pe.q=="alpha")
t_pl.filter="all" t_pl.order="az" t_pl.query="" t_pl.draft=""
A.pool_list_restore(t_pe)
assert(t_pl.filter=="new" && t_pl.order=="za" && t_pl.query=="alpha")
t_pl.filter="all" t_pl.order="az" t_pl.query="" t_pl.draft=""

// Every pool is read, a page at a time, before the list shows; the automatic read
// never puts one page in place of a longer list.
calls.clear()
A.pool_meta_load=fn(){}
H.page="resources" H.owner.accountId="" H.ux.resourceCursor=nil H.capability=""
A.owner_load_pools()
assert(calls.len()==1 && calls[0].service=="hagency.resources.list" && calls[0].args.after=="" && calls[0].args.limit==16)
calls[0].done({is_ok:true data:{resources:[t_res("res_1","m1")] nextAfter:"n1"}})
assert(!H.owner.poolsReady && calls.len()==2 && calls[1].args.after=="n1")
calls[1].done({is_ok:true data:{resources:[t_res("res_2","m2")] nextAfter:nil}})
assert(H.owner.poolsReady && H.resources.len()==2 && H.resource_after==nil)
let t_pp=A.web_refresh_plan()
t_pp.done({resources:[t_res("res_1","m1")] nextAfter:"n1"})
assert(H.resources.len()==2)
t_pp.done({resources:[t_res("res_3","m3")] nextAfter:nil})
assert(H.resources.len()==1 && H.resources[0].id=="res_3")
// An applicant's My Agents: the lists of their owner's Requests (an Agent whose
// authorization was revoked is on Removed), newest or oldest first, and a search.
H.entry_role="manager" H.owner.poolId="" calls.clear() H.busy=false
H.session={account:"@me:test" device:"device" canAdmitResources:false features:["resource-pool-agents-v1"]}
let t_mine=fn(id,state,at_ms,name,label,pool,period){
    let q=t_req(id,state,at_ms,name,"@me:test",label)
    q.poolId=pool q.resourceOwnerMxid="@owner:test"
    if period!=nil {q.currentPeriod={state:period}}
    return q
}
let t_six=[
    t_mine("m1","pending_approval",1000,"Alpha Bot","Pool Alpha","p1",nil),
    t_mine("m2","approved",3000,"Beta Bot","Beta Pool","p3",nil),
    t_mine("m3","approved",2000,"Gamma Bot","Pool Alpha","p1","revoked"),
    t_mine("m4","revoked",5000,"Delta Bot","Beta Pool","p3",nil),
    t_mine("m5","expired",4000,"Echo Bot","Pool Alpha","p1",nil),
    t_mine("m6","rejected",6000,"Foxtrot Bot","Beta Pool","p3",nil)
]
// Two local Agents, one running here and one on another device. They have no request time.
let t_local=[
    {id:"l2" displayName:"kilo bot" state:"active" generation:1 executionDeviceId:"device" local:{here:true service:{state:"running"}}},
    {id:"l1" displayName:"Juliet Bot" state:"active" generation:1 executionDeviceId:"other" local:{here:false service:{state:"stopped"}}}
]
let t_other=t_req("x1","approved",7000,"Other Bot","@other:test","Pool Alpha")
H.pool_agents=[] for q in t_six {H.pool_agents.push(q)} H.pool_agents.push(t_other)
H.pool_agent_after=nil H.ux.inboxReady=true H.pool_draft=nil H.local_list=[]
let t_m=H.my_agents
t_m.filter="all" t_m.order="new" t_m.query="" t_m.draft=""
let t_mv=A.my_agents_view()
assert(t_mv.total==6 && t_mv.counts.pending==1 && t_mv.counts.using==1 && t_mv.counts.removed==2 && t_mv.counts.expired==1)
assert(t_mv.rows[0].id=="m6" && t_mv.rows[5].id=="m1")
A.my_agents_filter("removed") t_mv=A.my_agents_view()
assert(t_mv.rows.len()==2 && t_mv.rows[0].id=="m4" && t_mv.rows[1].id=="m3")
A.my_agents_order_flip() t_mv=A.my_agents_view()
assert(t_m.order=="old" && t_mv.rows[0].id=="m3" && t_mv.rows[1].id=="m4")
A.my_agents_filter("using") t_mv=A.my_agents_view() assert(t_mv.rows.len()==1 && t_mv.rows[0].id=="m2")
A.my_agents_filter("expired") t_mv=A.my_agents_view() assert(t_mv.rows.len()==1 && t_mv.rows[0].id=="m5")
// Search: the Agent's name, its pool and the pool's owner, without regard to case.
A.my_agents_filter("all") A.my_agents_search(" beta POOL ")
t_mv=A.my_agents_view()
assert(t_m.query=="beta POOL" && t_mv.counts.all==3 && t_mv.counts.using==1 && t_mv.counts.removed==1 && t_mv.counts.pending==0)
A.my_agents_search("") t_m.order="new"

// Local Agents join the list: first on All, by name, and alone on Local. They are on no
// other list. A search finds one by name, and "Local" finds them all.
H.local_list=t_local
t_mv=A.my_agents_view()
assert(t_mv.total==8 && t_mv.counts.all==8 && t_mv.counts.local==2 && t_mv.counts.pending==1 && t_mv.shown==8)
assert(t_mv.locals.len()==2 && t_mv.locals[0].id=="l1" && t_mv.locals[1].id=="l2" && t_mv.rows.len()==6)
A.my_agents_filter("local") t_mv=A.my_agents_view() assert(t_mv.locals.len()==2 && t_mv.rows.len()==0 && t_mv.shown==2)
A.my_agents_filter("using") t_mv=A.my_agents_view() assert(t_mv.locals.len()==0 && t_mv.rows.len()==1)
A.my_agents_filter("all") A.my_agents_search("KILO") t_mv=A.my_agents_view()
assert(t_mv.counts.all==1 && t_mv.counts.local==1 && t_mv.locals[0].id=="l2" && t_mv.rows.len()==0)
A.my_agents_search(A.t("local","本地")) t_mv=A.my_agents_view() assert(t_mv.counts.all==2 && t_mv.counts.local==2)
A.my_agents_search("")

// The page: one list under its title, whose button adds a local Agent, then the search, the
// compact filter dropdown and the order.
H.page="pool_agents"
let t_ap=t_draw_applicant()
assert(!has(A.t("PROJECT AGENTS","项目 Agent")) && !has(A.t("Run a local Agent","运行本地 Agent")) && find(t_ap,"local_add")!=nil)
assert(has(A.t("Filter","筛选")) && has(A.t("All 8","全部 8")) && !has(A.t("FILTER LIST","筛选列表")) && find(t_ap,"my_agents_tip_open")!=nil)
assert(has(A.t("ALL AGENTS · 8","全部 Agent · 8")) && at("Juliet Bot")>=0 && at("Juliet Bot")<at("kilo bot") && at("kilo bot")<at("Foxtrot Bot"))
assert(has(A.t("Running · This device","运行中 · 本机")) && has(A.t("On another device","在其他设备上")) && has(A.t("Local · your own model account","本地 · 你自己的模型账号")))
find(t_ap,"my_agents_tip_open").on_click() assert(A.list_tip_is("my_agents"))
t_ap=t_draw_applicant()
assert(has(A.t("FILTER LIST","筛选列表")) && has(A.t("All 8","全部 8")) && has(A.t("Local 2","本地 2")) && has(A.t("Awaiting 1","待审批 1")) && has(A.t("In Use 1","使用中 1")) && has(A.t("Removed 2","已移除 2")) && has(A.t("Expired 1","已过期 1")))
find(t_ap,"my_agents_local").on_click() assert(t_m.filter=="local" && A.list_tip_is(""))
t_ap=t_draw_applicant()
assert(has(A.t("LOCAL · 2","本地 · 2")) && has("kilo bot") && !has("Beta Bot") && find(t_ap,"my_agents_order")==nil)
t_m.filter="all" H.local_list=[]
t_ap=t_draw_applicant()
assert(has(A.t("ALL AGENTS · 6","全部 Agent · 6")) && has(A.t("Newest first","最新在前")))
assert(at("Foxtrot Bot")>=0 && at("Foxtrot Bot")<at("Alpha Bot") && !has("Other Bot"))
assert(!has(A.t("FILTER LIST","筛选列表")) && find(t_ap,"my_agents_tip_open")!=nil)
find(t_ap,"my_agents_tip_open").on_click() assert(A.list_tip_is("my_agents"))
t_ap=t_draw_applicant() assert(has(A.t("FILTER LIST","筛选列表")) && has(A.t("Local 0","本地 0")))
find(t_ap,"my_agents_tip").on_toggle(false) assert(A.list_tip_is(""))
t_ap=t_draw_applicant()
find(t_ap,"my_agents_tip_open").on_click() t_ap=t_draw_applicant()
find(t_ap,"my_agents_removed").on_click() assert(t_m.filter=="removed" && A.list_tip_is(""))
t_ap=t_draw_applicant()
assert(has(A.t("REMOVED · 2","已移除 · 2")) && has("Delta Bot") && has("Gamma Bot") && !has("Beta Bot"))
find(t_ap,"my_agents_order").on_click() assert(t_m.order=="old")
t_ap=t_draw_applicant() assert(has(A.t("Oldest first","最早在前")) && at("Gamma Bot")<at("Delta Bot"))
// Typing keeps the draft; Return applies it. Nothing matches: say so, and the way back.
find(t_ap,"my_agents_search").on_change("zulu") assert(t_m.draft=="zulu" && t_m.query=="")
find(t_ap,"my_agents_search").on_return("zulu")
t_ap=t_draw_applicant()
assert(has(A.t("No Agents match “zulu”","没有找到“zulu”")) && find(t_ap,"my_agents_search_clear")!=nil)
find(t_ap,"my_agents_reset").on_click() assert(t_m.query=="" && t_m.draft=="" && t_m.filter=="removed")
t_m.filter="pending" H.pool_agents=[t_six[1]]
t_ap=t_draw_applicant()
assert(has(A.t("Nothing awaiting approval","没有等待审批的 Agent")) && has(A.t("Show All Agents","显示全部 Agent")))
find(t_ap,"my_agents_reset").on_click() assert(t_m.filter=="all")
// Local, with no local Agent: the way to add one here; where this computer can't run one, why.
t_m.filter="local"
t_ap=t_draw_applicant()
assert(has(A.t("No local Agents yet","还没有本地 Agent")) && find(t_ap,"my_agents_local_first")!=nil && find(t_ap,"my_agents_reset")==nil)
H.session.localAgentsHere=false H.session.localAgentsNeed="other_account"
t_ap=t_draw_applicant()
assert(has(A.t("No local Agents on this computer","这台电脑不能运行本地 Agent")) && has(A.local_need_text()) && find(t_ap,"my_agents_local_first")==nil && find(t_ap,"local_add")==nil && find(t_ap,"my_agents_reset")!=nil)
H.session.localAgentsHere=true H.session.localAgentsNeed="" t_m.filter="all"
// No Agents at all: no search or lists, but the two ways to one.
H.pool_agents=[]
t_ap=t_draw_applicant()
assert(find(t_ap,"my_agents_search")==nil && find(t_ap,"my_agents_tip_open")==nil && !has(A.t("No project Agents yet","还没有项目 Agent")))
assert(has(A.t("Add Local Agent","添加本地 Agent")) && has(A.t("Request an Agent from a Pool","向资源池申请 Agent")) && find(t_ap,"my_agents_local_first")!=nil && find(t_ap,"my_agents_to_pools")!=nil)
assert(has(A.t("HOW TO GET AN AGENT","怎么获得 Agent")) && has(A.t("Add a local Agent","添加本地 Agent")) && has(A.t("WHAT EACH LIST SHOWS","各列表显示什么")))
H.session.localAgentsHere=false
t_ap=t_draw_applicant()
assert(has(A.t("No local Agents on this computer","这台电脑不能运行本地 Agent")) && find(t_ap,"my_agents_local_first")==nil && find(t_ap,"local_add")==nil && find(t_ap,"my_agents_to_pools")!=nil)
H.session.localAgentsHere=true
t_m.order="new"

// An applicant's Resource Pools: Open, Requested and Not Open, by name, and a search.
H.page="pools"
H.pool_agents=[] for q in t_six {H.pool_agents.push(q)}
H.pool_rows=[
    {id:"p1" label:"Zeta Pool" ownerMxid:"@owner:test" canRequest:true capabilities:["coding"] publishedTokens:nil},
    {id:"p2" label:"alpha pool" ownerMxid:"@ann:test" canRequest:false capabilities:[] blockingReason:"pool_not_shared_with_account" publishedTokens:nil},
    {id:"p3" label:"Beta Pool" ownerMxid:"@owner:test" canRequest:true capabilities:["docs"] publishedTokens:2000000}
]
H.pool_after=nil
let t_c=H.pool_cat
t_c.filter="all" t_c.order="az" t_c.query="" t_c.draft=""
// p1 holds Alpha Bot, awaiting approval; p3 holds Beta Bot, in use. p2's only Agent had its
// authorization revoked: My Agents lists it as removed, so the pool is not Requested.
H.pool_agents.push(t_mine("m7","approved",500,"Hotel Bot","alpha pool","p2","revoked"))
let t_cv=A.pool_cat_view()
assert(A.my_pool_agents("p1")=="Alpha Bot" && A.my_pool_agents("p2")=="" && A.my_pool_agents("p3")=="Beta Bot")
assert(t_cv.counts.all==3 && t_cv.counts.open==2 && t_cv.counts.closed==1 && t_cv.counts.mine==2)
assert(t_cv.rows[0].id=="p2" && t_cv.rows[1].id=="p3" && t_cv.rows[2].id=="p1")
A.pool_cat_order_flip() t_cv=A.pool_cat_view() assert(t_c.order=="za" && t_cv.rows[0].id=="p1" && t_cv.rows[2].id=="p2")
A.pool_cat_filter("closed") t_cv=A.pool_cat_view() assert(t_cv.rows.len()==1 && t_cv.rows[0].id=="p2")
A.pool_cat_filter("mine") t_cv=A.pool_cat_view() assert(t_cv.rows.len()==2 && t_cv.rows[0].id=="p1" && t_cv.rows[1].id=="p3")
// Search: the pool's name, its owner and its capabilities; counts follow it.
A.pool_cat_filter("all") A.pool_cat_search("ANN") t_cv=A.pool_cat_view()
assert(t_c.query=="ANN" && t_cv.rows.len()==1 && t_cv.rows[0].id=="p2" && t_cv.counts.closed==1 && t_cv.counts.open==0)
A.pool_cat_search(A.capability_label("docs")) t_cv=A.pool_cat_view() assert(t_cv.rows.len()==1 && t_cv.rows[0].id=="p3")
A.pool_cat_search("") t_c.order="az"
let t_cp=t_draw_applicant()
assert(has(A.t("Filter","筛选")) && has(A.t("All 3","全部 3")) && !has(A.t("FILTER LIST","筛选列表")) && find(t_cp,"pool_cat_tip_open")!=nil)
assert(has(A.t("ALL POOLS · 3","全部资源池 · 3")) && has(A.t("Name A–Z","名称 A–Z")))
find(t_cp,"pool_cat_tip_open").on_click() assert(A.list_tip_is("pool_catalog"))
t_cp=t_draw_applicant()
assert(has(A.t("FILTER LIST","筛选列表")) && has(A.t("All 3","全部 3")) && has(A.t("Open 2","可申请 2")) && has(A.t("Requested 2","已申请 2")) && has(A.t("Not Open 1","未开放 1")))
find(t_cp,"pool_cat_tip").on_toggle(false) assert(A.list_tip_is(""))
t_cp=t_draw_applicant()
assert(at("alpha pool")>=0 && at("alpha pool")<at("Beta Pool") && at("Beta Pool")<at("Zeta Pool"))
// Above the pools, this computer: a local Agent needs no request. Where this computer can't run
// one, the row says why and offers nothing.
assert(has(A.t("THIS COMPUTER","这台电脑")) && has(A.t("Local Agents","本地 Agent")) && find(t_cp,"pool_local_add")!=nil && !has(A.t("Not here","不可用")))
assert(at(A.t("THIS COMPUTER","这台电脑"))<at(A.t("All 3","全部 3")))
H.local_list=t_local t_cp=t_draw_applicant()
// Only the ones on this computer: Juliet runs on another device.
assert(has(A.t("My Agents: ","我的 Agent：")+"kilo bot") && A.my_local_names()=="kilo bot")
H.local_list=[{id:"l3" displayName:"Mike Bot" state:"active" generation:1 executionDeviceId:"device" local:nil}] t_cp=t_draw_applicant()
assert(A.my_local_names()=="" && !has(A.t("My Agents: ","我的 Agent：")))
H.local_list=t_local
H.session.localAgentsHere=false H.session.localAgentsNeed="other_account" t_cp=t_draw_applicant()
assert(has(A.local_need_short()) && has(A.t("Not here","不可用")) && find(t_cp,"pool_local_add")==nil)
H.session.localAgentsHere=true H.session.localAgentsNeed="" H.local_list=[] t_cp=t_draw_applicant()
find(t_cp,"pool_cat_tip_open").on_click() t_cp=t_draw_applicant()
find(t_cp,"pool_cat_closed").on_click() assert(t_c.filter=="closed" && A.list_tip_is(""))
t_cp=t_draw_applicant() assert(has("alpha pool") && !has("Zeta Pool") && has(A.t("NOT OPEN · 1","未开放 · 1")))
find(t_cp,"pool_cat_search").on_return("zzz")
t_cp=t_draw_applicant() assert(has(A.t("No pools match “zzz”","没有找到“zzz”")) && find(t_cp,"pool_cat_search_clear")!=nil)
find(t_cp,"pool_cat_reset").on_click() assert(t_c.query=="" && t_c.filter=="closed")
t_cp=t_draw_applicant() assert(has("alpha pool") && find(t_cp,"pool_cat_reset")==nil)
t_c.filter="all" t_cp=t_draw_applicant()
find(t_cp,"pool_cat_order").on_click() assert(t_c.order=="za")
t_cp=t_draw_applicant() assert(has(A.t("Name Z–A","名称 Z–A")) && at("Zeta Pool")<at("Beta Pool"))
t_c.filter="all" t_c.order="az"

// Every pool and every one of the applicant's Agents is read, a page at a time.
calls.clear() H.busy=false
A.load_pools(nil)
assert(calls.len()==1 && calls[0].service=="hagency.pools.list" && calls[0].args.after==nil)
calls[0].done({is_ok:true data:{items:[{id:"q1" label:"Q1" ownerMxid:"@o:test" canRequest:true capabilities:[] publishedTokens:nil}] nextAfter:"n1"}})
assert(calls.len()==2 && calls[1].service=="hagency.pools.list" && calls[1].args.after=="n1")
calls[1].done({is_ok:true data:{items:[{id:"q2" label:"Q2" ownerMxid:"@o:test" canRequest:false capabilities:[] publishedTokens:nil}] nextAfter:nil}})
// The pools page reads the local Agents too, for the row above the pools.
assert(H.pool_rows.len()==2 && H.pool_after==nil && calls.len()==4 && calls[2].service=="hagency.personal_agents.list" && calls[2].args.after==nil)
assert(calls[3].service=="hagency.pools.agents.list" && calls[3].args.after==nil && calls[3].args.needsMyAction==false)
calls[3].done({is_ok:true data:{items:[t_six[0]] nextAfter:"m1"}})
assert(calls.len()==5 && calls[4].args.after=="m1" && !H.ux.inboxReady)
calls[4].done({is_ok:true data:{items:[t_six[1],t_six[2]] nextAfter:nil}})
assert(H.pool_agents.len()==3 && H.pool_agent_after==nil && H.ux.inboxReady)
// Local Agents are read a page at a time as well, then each one's status.
calls[2].done({is_ok:true data:{protocol:"hagency-personal-settings-v1" items:[t_local[0]] nextAfter:"l2"}})
assert(H.local_list.len()==0 && calls.len()==6 && calls[5].service=="hagency.personal_agents.list" && calls[5].args.after=="l2")
calls[5].done({is_ok:true data:{protocol:"hagency-personal-settings-v1" items:[t_local[1]] nextAfter:nil}})
assert(H.local_list.len()==2 && calls.len()==8 && calls[6].service=="hagency.personal_agents.status" && calls[6].args.id=="l2" && calls[7].args.id=="l1")
calls[6].done({is_ok:true data:{here:true service:{state:"running"}}})
assert(H.local_list[0].local.service.state=="running" && H.local_list[1].local==nil)
// The automatic read replaces a list that fits on one page, and reads a longer one again behind it.
H.page="pool_agents" calls.clear()
let t_mp=A.web_refresh_plan()
assert(t_mp.service=="hagency.pools.agents.list" && t_mp.args.after==nil && t_mp.args.needsMyAction==false)
t_mp.done({items:[t_six[0]] nextAfter:"more"})
assert(H.pool_agents.len()==3 && calls.len()==1 && calls[0].args.after==nil)
calls[0].done({is_ok:true data:{items:[t_six[3]] nextAfter:"x"}})
assert(H.pool_agents.len()==3 && calls.len()==2 && calls[1].args.after=="x")
calls[1].done({is_ok:true data:{items:[t_six[4]] nextAfter:nil}})
assert(H.pool_agents.len()==2 && H.pool_agents[0].id=="m4")
t_mp.done({items:[t_six[5]] nextAfter:nil})
assert(H.pool_agents.len()==1 && H.pool_agents[0].id=="m6")
// Ended Agents come off My Agents at once: all those the list shows, from its foot, or one from
// its page, and the note that says so can undo it. They are kept off on this device; one still
// open never comes off, whatever was kept.
let t_writes=[]
let fs={exists:fn(path){return false} read:fn(path){return "{}"} write:fn(path,data){t_writes.push({path:path data:data}) return true}}
H.pool_agents=[] for q in t_six {H.pool_agents.push(q)}
H.local_list=[] t_m.filter="all" t_m.query="" t_m.draft="" t_m.order="new" H.my_note=nil H.my_undo=nil
t_six[2].canCancel=true
t_mv=A.my_agents_view()
assert(t_mv.ended.len()==3 && t_mv.ended[0]=="m6" && t_mv.ended[1]=="m4" && t_mv.ended[2]=="m5")
A.my_agents_filter("removed") t_mv=A.my_agents_view() assert(t_mv.ended.len()==1 && t_mv.ended[0]=="m4")
A.my_agents_filter("all")
H.page="pool_agents"
t_ap=t_draw_applicant()
assert(has(A.t("Remove 3 Ended Agents","移除 3 个已结束的 Agent")) && find(t_ap,"my_agents_note_done")==nil)
find(t_ap,"my_agents_clear").on_click()
t_mv=A.my_agents_view()
assert(A.alert_kind()=="" && t_mv.total==3 && t_mv.ended.len()==0 && t_mv.counts.removed==1 && t_mv.counts.expired==0)
assert(t_writes.len()==1 && t_writes[0].path=="my-agents-hidden-v1.json" && A.my_hidden_has("m4") && !A.my_hidden_has("m3"))
assert(H.my_note==A.t("Removed 3 ended Agents from My Agents.","已从「我的 Agent」中移除 3 个已结束的 Agent。") && H.my_undo.len()==3)
t_ap=t_draw_applicant()
assert(has(H.my_note) && find(t_ap,"my_agents_clear")==nil && !has("Delta Bot") && has("Gamma Bot") && find(t_ap,"my_agents_note_undo")!=nil)
// Undo: they are back, and so is the way to remove them.
find(t_ap,"my_agents_note_undo").on_click()
t_mv=A.my_agents_view()
assert(H.my_note==nil && H.my_undo==nil && t_mv.total==6 && t_mv.ended.len()==3 && !A.my_hidden_has("m4") && t_writes.len()==2)
// Removed again; OK keeps them off.
A.my_agents_clear() t_ap=t_draw_applicant()
find(t_ap,"my_agents_note_done").on_click() assert(H.my_note==nil && H.my_undo==nil && A.my_hidden_has("m4"))
// An open Agent kept by mistake still shows.
let t_kept=A.my_hidden_add(["m3"]) t_mv=A.my_agents_view() assert(t_mv.total==3)
// One ended Agent, from its page: off at once, then back on My Agents, which says so.
let t_gone=t_mine("m7","cancelled",8000,"Hotel Bot","Pool Alpha","p1",nil)
H.pool_agents.push(t_gone)
H.page="pool_agent" H.pool_detail=t_gone H.pool_confirm=""
assert(A.my_agent_ended(t_gone))
A.my_agent_hide()
assert(H.page=="pool_agents" && A.alert_kind()=="" && A.my_hidden_has("m7") && H.my_undo.len()==1 && H.my_undo[0]=="m7")
assert(H.my_note==A.t("Removed “Hotel Bot” from My Agents.","已从「我的 Agent」中移除「Hotel Bot」。"))
assert(A.my_agents_view().total==3)
// The note and its undo are for that visit only.
H.page="pools" A.nav_track() assert(H.my_note==nil && H.my_undo==nil)
// What was removed is read back for this account only.
let t_store={version:1 account:"@me:test" ids:["m4","m5",3,"m6"]}
fs.exists=fn(path){return path=="my-agents-hidden-v1.json"} fs.read=fn(path){return t_store.to_json()}
A.my_hidden_load() assert(A.my_hidden_ids().len()==3 && A.my_hidden_has("m4") && A.my_hidden_has("m6") && !A.my_hidden_has("m7") && !A.my_hidden_has("m"))
t_store.account="@other:test" A.my_hidden_load() assert(A.my_hidden_ids().len()==0 && !A.my_hidden_has("m4"))
H.pool_agents=[] H.page="pool_agents" H.my_hidden=nil H.busy=false calls.clear()
'''

def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("vm", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    args.output.mkdir(parents=True, exist_ok=True)
    source = (APP / "bundle/main.splash").read_text()
    results = []
    for language in ["en", "zh-CN"]:
        path = args.output / (language + ".splash")
        requests = source[source.index('    if H.ready && A.reqs_page() {View{'):source.index('    if H.ready && (H.page=="pools" || H.page=="pool_apply"')]
        pools = source[source.index('        if H.page == "resources" {View{'):source.index('        if H.page == "pool_create" && H.pool_create!=nil')]
        start = source.index('    if H.ready && (H.page=="pools" || H.page=="pool_apply"')
        applicant = source[start:source.index('    if H.needs_signin {mod.widgets.HagencyCard{', start)]
        checks = CHECKS.replace("@@REQUESTS@@", requests).replace("@@POOLS@@", pools).replace("@@APPLICANT@@", applicant)
        path.write_text(fixture(source + checks, language))
        result = subprocess.run([str(args.vm.resolve()), "root", str(path)], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        path.with_suffix(".log").write_text(result.stdout)
        if result.returncode != 0:
            print(f"FAIL {language}:\n{result.stdout}", flush=True)
        results.append({"language": language, "passed": result.returncode == 0})
    (args.output / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results))
    raise SystemExit(not all(result["passed"] for result in results))

if __name__ == "__main__":
    main()
