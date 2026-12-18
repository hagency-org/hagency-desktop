#!/usr/bin/env python3
"""My Agents re-reads only while shown, and draws each round at most once (P0-13).

Evaluates the shipped bundle in the pinned Splash VM, in EN/CN. The list re-reads
every few seconds while the page is open and shown, never while hidden, and at once
when shown again. A round reads at most 8 statuses at a time (the host serves 32
requests at once), draws once after its last status if one changed, and draws
nothing when the list and every status are unchanged. Timers and host replies are
fixtures; no pixels are checked.
"""
import argparse,json,subprocess
from pathlib import Path
from check_full_bundle import APP,fixture

SETUP='''
let H=mod.hagency let A=mod.local_poll_actions
let calls=[] let replies=[] let delays=[] let draws=[0]
host.request=fn(service,args,done){calls.push({service:service args:args done:done answered:false})}
start_timeout=fn(delay,done){delays.push({delay:delay done:done})}
A.redraw=fn(){draws[0]=draws[0]+1}
H.ready=true H.needs_signin=false H.command=nil H.busy=false H.local_list=nil H.local_poll_armed=false
H.page="pool_agents" H.webRefresh.visible=true
let list=fn(items){return {is_ok:true data:{protocol:"hagency-personal-settings-v1" items:items nextAfter:nil}}}
let agents=fn(n){let rows=[] for i in n {rows.push({id:"l"+i displayName:"Bot "+i state:"active"})} return rows}
let running=fn(id){return {is_ok:true data:{here:true agentId:id service:{state:"running"} chat:nil rooms:[]}}}
let pending=fn(service){let out=[] for c in calls {if c.service==service && !c.answered {out.push(c)}} return out}
let answer=fn(c,reply){c.answered=true c.done(reply)}
let answer_statuses=fn(){let n=0 let open=pending("hagency.personal_agents.status")
    while open.len()>0 {for c in open {answer(c,running(c.args.id)) n=n+1} open=pending("hagency.personal_agents.status")}
    return n}
'''
CASES={
    'a_round_reads_eight_statuses_at_a_time_and_draws_once':'''A.load_local_list()
answer(pending("hagency.personal_agents.list")[0],list(agents(20)))
assert(pending("hagency.personal_agents.status").len()==8)
let before=draws[0]
assert(answer_statuses()==20)
assert(draws[0]==before+1)''',
    'an_unchanged_re_read_draws_nothing':'''A.load_local_list()
answer(pending("hagency.personal_agents.list")[0],list(agents(5)))
answer_statuses()
assert(delays.len()==1 && delays[0].delay==A.local_poll_secs)
let before=draws[0]
delays[0].done()
answer(pending("hagency.personal_agents.list")[0],list(agents(5)))
assert(answer_statuses()==5)
assert(draws[0]==before)''',
    'a_changed_status_draws_once':'''A.load_local_list()
answer(pending("hagency.personal_agents.list")[0],list(agents(3)))
answer_statuses()
delays[0].done()
answer(pending("hagency.personal_agents.list")[0],list(agents(3)))
let before=draws[0]
let open=pending("hagency.personal_agents.status")
answer(open[0],{is_ok:true data:{here:true agentId:"l0" service:{state:"stopped"} chat:nil rooms:[]}})
answer(open[1],running("l1")) answer(open[2],running("l2"))
assert(draws[0]==before+1 && H.local_list[0].local.service.state=="stopped")''',
    'hidden_page_stops_re_reading':'''A.load_local_list()
answer(pending("hagency.personal_agents.list")[0],list(agents(2)))
answer_statuses()
A.web_visibility(false)
let lists=calls.len()
delays[0].done()
assert(calls.len()==lists && delays.len()==1)
A.web_visibility(true)
assert(pending("hagency.personal_agents.list").len()==1)''',
}

def main():
    p=argparse.ArgumentParser();p.add_argument('vm',type=Path);p.add_argument('--output',type=Path,required=True);a=p.parse_args();a.output.mkdir(parents=True,exist_ok=True)
    source=(APP/'bundle/main.splash').read_text()
    results=[]
    for language in ['en','zh-CN']:
        prefix=fixture(source+'\nmod.local_poll_actions=A\n',language)
        for name,case in CASES.items():
            script=a.output/f'{language}-{name}.splash'
            script.write_text(prefix+SETUP+case+'\ntrue\n')
            r=subprocess.run([str(a.vm.resolve()),'eval',str(script)],text=True,stdout=subprocess.PIPE,stderr=subprocess.STDOUT)
            script.with_suffix('.log').write_text(r.stdout)
            results.append({'case':name,'language':language,'passed':r.returncode==0})
    (a.output/'report.json').write_text(json.dumps({'checks':results},indent=2)+'\n')
    print(json.dumps({'passed':sum(r['passed'] for r in results),'total':len(results),'failed':[r for r in results if not r['passed']]}))
    raise SystemExit(not all(r['passed'] for r in results))
if __name__=='__main__':main()
