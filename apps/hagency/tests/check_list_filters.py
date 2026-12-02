#!/usr/bin/env python3
"""The owner's Agent requests and Pools lists: their lists, search and order,
read over every page, drawn as the pages draw them."""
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

// The page: search, the five lists with their counts, and the order beside the first label.
t_r.filter="pending" t_r.order="new"
let t_page=t_draw()
assert(has(A.t("All 7","全部 7")) && has(A.t("New 2","新申请 2")) && has(A.t("In Use 1","使用中 1")) && has(A.t("Removed 2","已移除 2")) && has(A.t("Expired 1","已过期 1")))
assert(has(A.t("NEEDS YOUR DECISION · 2","需要你决定 · 2")) && has(A.t("Newest first","最新在前")))
assert(has("Golf Bot") && has("Alpha Bot") && !has("Beta Bot") && at("Golf Bot")<at("Alpha Bot"))
assert(find(t_page,"reqs_search")!=nil && find(t_page,"reqs_search_clear")==nil)
find(t_page,"reqs_order").on_click() assert(t_r.order=="old")
t_page=t_draw() assert(has(A.t("Oldest first","最早在前")) && at("Alpha Bot")<at("Golf Bot"))
find(t_page,"owner_removed").on_click() assert(t_r.filter=="removed")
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
find(t_page,"owner_expired").on_click()
t_page=t_draw()
assert(has(A.t("No requests match “delta”","没有找到“delta”")) && find(t_page,"owner_history")!=nil)
find(t_page,"requests_none_reset").on_click()
assert(t_r.query=="" && t_r.draft=="" && t_r.filter=="expired")
t_r.items=[t_seven[0],t_seven[1]]
t_page=t_draw()
assert(has(A.t("Nothing expired","没有已过期的申请")) && has(A.t("Show All Requests","显示全部申请")))
find(t_page,"requests_none_reset").on_click()
assert(t_r.filter=="all")
// No requests at all: no search or lists, the same empty page as before.
t_r.items=[] t_r.filter="pending"
t_page=t_draw()
assert(find(t_page,"reqs_search")==nil && find(t_page,"owner_pending")==nil && has(A.t("Nothing to review","没有等你审批的申请")))
// "Stop Some Agents" keeps its own view, without the lists.
H.page="pool_requests" t_r.hint="stop" t_r.pool="pool_1" t_r.label="Pool Alpha" t_r.items=t_seven
t_page=t_draw()
assert(find(t_page,"reqs_search")==nil && find(t_page,"owner_pending")==nil)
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

// The Pools page: search, the four lists, and the order beside the list's label.
H.page="resources" H.owner.poolsReady=true H.owner.accountId="" H.owner.accountLabel="" H.resource_after=nil H.notice="" H.pool_list_result=nil
H.pool_meta={epoch:0 conns:[] connsError:false grants:[] grantsError:false requests:nil counts:[] now:nil board:nil boardState:"ready"}
H.resources=[t_res("res_bbbbbbbb","beta-model"),t_res("res_aaaaaaaa","alpha-model")]
t_pl.filter="all" t_pl.order="az" t_pl.query="" t_pl.draft=""
let t_pools=t_draw_pools()
assert(has(A.t("All 2","全部 2")) && has(A.t("New 2","新建 2")) && has(A.t("Published 0","已发布 0")) && has(A.t("Expired 0","已过期 0")))
assert(has(A.t("ALL POOLS · 2","全部资源池 · 2")) && has(A.t("Name A–Z","名称 A–Z")))
assert(at("alpha-model")>=0 && at("alpha-model")<at("beta-model"))
find(t_pools,"pool_list_order").on_click()
t_pools=t_draw_pools() assert(has(A.t("Name Z–A","名称 Z–A")) && at("beta-model")<at("alpha-model"))
find(t_pools,"pool_list_published").on_click() assert(t_pl.filter=="published")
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
        checks = CHECKS.replace("@@REQUESTS@@", requests).replace("@@POOLS@@", pools)
        path.write_text(fixture(source + checks, language))
        result = subprocess.run([str(args.vm.resolve()), "root", str(path)], text=True, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
        path.with_suffix(".log").write_text(result.stdout)
        results.append({"language": language, "passed": result.returncode == 0})
    (args.output / "report.json").write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results))
    raise SystemExit(not all(result["passed"] for result in results))

if __name__ == "__main__":
    main()
