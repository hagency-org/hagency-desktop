//! Exact original event, immutable startup retry, and Run/Stop regressions.
use super::*;
fn offer(c:&SharedRuntimeCommand,id:&str,revision:u64)->SharedDemandOffer {
    SharedDemandOffer {version:1,demand_id:id.into(),assignment_id:c.assignment_id.clone(),event_id:format!("${id}"),event_digest:"e".repeat(64),control_revision:revision,received_at_ms:graphs::now_ms().unwrap(),predecessor_command_id:c.command_id.clone(),predecessor_command_digest:digest(c)}
}
fn proof_for(f:&Fixture,o:&SharedDemandOffer)->VerifiedSharedDemand {
    VerifiedSharedDemand::new(enrollment(f),o.clone(),digest(o),graphs::now_ms().unwrap(),Instant::now()+Duration::from_secs(20)).unwrap()
}
async fn status(f:&Fixture,c:&SharedRuntimeCommand,o:&SharedDemandOffer)->SharedBudgetDemandStatus {
    let s=f.registry.shared_budget_successor_selection(enrollment(f),c.clone()).await.unwrap();
    SharedBudgetDemandStatus {offer:o.clone(),demand_digest:digest(o),state:"offered".into(),execution_budget:s.execution_budget,original_block:None,runtime_command_id:None,binding:None}
}
fn verified(f:&Fixture,s:SharedBudgetDemandStatus)->VerifiedSharedBudgetDemand {VerifiedSharedBudgetDemand::new(proof_for(f,&s.offer),s).unwrap()}
async fn prepare(f:&Fixture,c:&SharedRuntimeCommand,s:SharedBudgetDemandStatus)->Result<SharedBudgetDemandIntent,Error>{
    f.registry.prepare_shared_budget_demand(verified(f,s),c.clone()).await
}
async fn command_for(f:&Fixture,c:&SharedRuntimeCommand,input:&SharedBudgetDemandStartInput)->SharedBudgetAttemptCommand {
    let mut result=next(f,c,"demand_runtime").await;
    result.start_intent_id=input.start.start_intent_id.clone();result.predecessor=input.start.predecessor.clone();
    result.execution_budget=input.start.execution_budget.clone();result.budget_observation=input.start.budget_observation.clone();result
}
async fn count(f:&Fixture,table:&'static str)->u64 {
    f.registry.0.store.call(1024,move|db|Ok(db.db.query_row(&format!("SELECT count(*) FROM {table}"),[],|r|r.get(0))?)).await.unwrap()
}
#[tokio::test]
async fn budget_execution_v3_demand_retry_restarts_keep_exact_request_and_manual_lanes_separate(){
    let(mut f,c)=synthetic().await;let o=offer(&c,"durable_budget",1);let s=status(&f,&c,&o).await;
    let(a,b)=tokio::join!(prepare(&f,&c,s.clone()),prepare(&f,&c,s.clone()));
    let input=a.unwrap().input().unwrap().clone();assert_eq!(digest(&input),digest(b.unwrap().input().unwrap()));
    assert_eq!(count(&f,"owner_shared_budget_start_intents").await,1);
    assert!(f.registry.recover_shared_budget_attempt_start(cleanup(&f,&c,1).await,c.clone(),input.start.predecessor.command_digest.clone()).await.unwrap().is_none());
    assert!(f.registry.prepare_shared_budget_attempt_start(enrollment(&f),c.clone(),input.start.start_intent_id.clone()).await.is_err());
    f.registry.shutdown().await.unwrap();f.registry=OwnerResourceRegistry::open_root(&f._temp.path().join("owner")).unwrap();
    assert_eq!(digest(prepare(&f,&c,s).await.unwrap().input().unwrap()),digest(&input));
    increase(&f,&c,"after_uncertain_start",25).await;
    let newer=status(&f,&c,&o).await;
    assert_eq!(digest(prepare(&f,&c,newer).await.unwrap().input().unwrap()),digest(&input),"never rebase an uncertain start onto more budget");
    let command=command_for(&f,&c,&input).await;
    assert!(f.registry.claim_shared_budget_successor(delivery(&f,command)).await.is_err());
    assert_eq!(count(&f,"owner_shared_budget_start_intents").await,1);
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn budget_execution_v3_demand_reassesses_original_v2_budget_block_without_rewriting_it(){
    let(f,c)=synthetic().await;
    call(&f,&c,"retained_overrun","settled",150,231,true,false).await;
    let o=offer(&c,"original_block",1);
    let old=f.registry.prepare_shared_demand(proof_for(&f,&o),c.clone(),None).await.unwrap();
    assert_eq!(*old.disposition(),SharedDemandDisposition::BudgetBlocked);
    let original_hash=digest(&json!({"demandDigest":digest(&o),"expectedControlRevision":1,"reason":"budget_blocked","budget":old.budget().unwrap().observation}));
    increase(&f,&c,"restore_capacity",100).await;
    let mut s=status(&f,&c,&o).await;
    assert!(prepare(&f,&c,s.clone()).await.is_err(),"missing original block cannot be substituted");
    s.original_block=Some(SharedOriginalBudgetBlock{reason:"budget_blocked".into(),payload_digest:original_hash});
    let input=prepare(&f,&c,s).await.unwrap().input().unwrap().clone();
    assert_eq!(input.start.budget_observation.known_consumed_tokens,231);
    assert_eq!(input.start.budget_observation.remaining_tokens,69);
    assert_eq!(input.demand_digest,digest(&o));assert_eq!(input.expected_control_revision,1);
    assert_eq!(count(&f,"owner_shared_demands").await,1);
    assert_eq!(count(&f,"owner_shared_demand_decisions").await,1);
    assert_eq!(count(&f,"owner_shared_budget_demand_decisions").await,1);
    let unchanged=f.registry.recover_shared_demand(cleanup(&f,&c,1).await,o.demand_id).await.unwrap().unwrap();
    assert_eq!(digest(unchanged.budget().unwrap()),digest(old.budget().unwrap()));
    let command=command_for(&f,&c,&input).await;
    let SharedBudgetAttemptClaim::Issued(custody)=f.registry.claim_shared_budget_successor(delivery(&f,command)).await.unwrap() else{panic!("one claim")};
    assert_eq!(custody.demand_control_revision(),Some(1));
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn budget_execution_v3_demand_each_head_appends_block_then_start_for_same_event(){
    let(f,c)=synthetic().await;
    call(&f,&c,"complete_overrun","settled",150,231,true,false).await;
    let o=offer(&c,"v3_block",1);let s=status(&f,&c,&o).await;
    let blocked=prepare(&f,&c,s.clone()).await.unwrap();assert_eq!(*blocked.disposition(),SharedDemandDisposition::BudgetBlocked);
    let block_hash=digest(blocked.block().unwrap());
    assert_eq!(digest(prepare(&f,&c,s).await.unwrap().block().unwrap()),block_hash);
    increase(&f,&c,"too_small",10).await;
    assert_eq!(*prepare(&f,&c,status(&f,&c,&o).await).await.unwrap().disposition(),SharedDemandDisposition::BudgetBlocked);
    increase(&f,&c,"enough",30).await;
    let started=prepare(&f,&c,status(&f,&c,&o).await).await.unwrap();assert!(started.input().is_some());
    assert_eq!(count(&f,"owner_shared_budget_demand_decisions").await,3);
    assert_eq!(count(&f,"owner_shared_budget_start_intents").await,1);
    assert_eq!(count(&f,"owner_shared_demands").await,1);
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn budget_execution_v3_demand_stop_cannot_be_bypassed_by_delta_or_old_run(){
    let(f,c)=synthetic().await;
    let o=offer(&c,"old_run",1);let s=status(&f,&c,&o).await;let input=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().clone();
    let command=command_for(&f,&c,&input).await;
    f.registry.stop_shared_demand_revision(cleanup(&f,&c,1).await,1).await.unwrap();
    assert!(prepare(&f,&c,s).await.is_err());
    assert!(f.registry.claim_shared_budget_successor(delivery(&f,command)).await.is_err());
    increase(&f,&c,"after_stop",25).await;
    assert!(prepare(&f,&c,status(&f,&c,&o).await).await.is_err());
    let later=offer(&c,"new_run",3);
    let later=prepare(&f,&c,status(&f,&c,&later).await).await.unwrap();assert_eq!(*later.disposition(),SharedDemandDisposition::Pending,"uncertain older start still owns predecessor");
    assert_eq!(count(&f,"owner_shared_budget_start_intents").await,1);
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn budget_execution_v3_demand_new_run_after_stop_has_exact_control_pin(){
    let(f,c)=synthetic().await;
    f.registry.stop_shared_demand_revision(cleanup(&f,&c,1).await,1).await.unwrap();
    let o=offer(&c,"fresh_run",3);let input=prepare(&f,&c,status(&f,&c,&o).await).await.unwrap().input().unwrap().clone();
    let command=command_for(&f,&c,&input).await;
    let SharedBudgetAttemptClaim::Issued(custody)=f.registry.claim_shared_budget_successor(delivery(&f,command)).await.unwrap()else{panic!("new run claim")};
    assert_eq!(custody.demand_control_revision(),Some(3));
    f.registry.shutdown().await.unwrap();
}
#[tokio::test]
async fn budget_execution_v3_demand_failed_decision_rolls_back_offer_control_and_start(){
    let(f,c)=synthetic().await;let o=offer(&c,"atomic",1);let s=status(&f,&c,&o).await;
    f.registry.0.store.call(1024,|db|{db.db.execute_batch("CREATE TRIGGER fail_budget_demand BEFORE INSERT ON owner_shared_budget_demand_decisions BEGIN SELECT RAISE(ABORT,'test injected failure'); END;")?;Ok(())}).await.unwrap();
    assert!(prepare(&f,&c,s.clone()).await.is_err());
    for t in ["owner_shared_demands","owner_shared_demand_controls","owner_shared_budget_start_intents","owner_shared_budget_demand_decisions"] {assert_eq!(count(&f,t).await,0,"{t}");}
    f.registry.0.store.call(1024,|db|{db.db.execute_batch("DROP TRIGGER fail_budget_demand;")?;Ok(())}).await.unwrap();
    assert!(prepare(&f,&c,s).await.unwrap().input().is_some());
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_terminal_unstarted_demand_unblocks_only_new_event() {
    let(mut f,c)=synthetic().await;
    call(&f,&c,"retained_unknown","unknown",40,7,false,false).await;
    let old=offer(&c,"old_failed_demand",1);let old_status=status(&f,&c,&old).await;
    let input=prepare(&f,&c,old_status.clone()).await.unwrap().input().unwrap().clone();
    let failed=command_for(&f,&c,&input).await;
    f.registry.fence_shared_budget_successor(cleanup(&f,&c,1).await,failed.clone()).await.unwrap();
    f.registry.record_unstarted_shared_budget_attempt(cleanup(&f,&c,1).await,failed.clone()).await.unwrap().unwrap();
    let mut new=offer(&c,"new_research",1);new.received_at_ms=old.received_at_ms+1;
    new.predecessor_command_id=failed.command_id.clone();new.predecessor_command_digest=digest(&failed);
    let new_status=status(&f,&c,&new).await;
    assert_eq!(*prepare(&f,&c,new_status.clone()).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    assert!(f.registry.retain_shared_budget_demand_terminal(verified(&f,old_status.clone()),c.clone()).await.is_err());
    let mut terminal=old_status;terminal.state="head_changed".into();terminal.runtime_command_id=Some(failed.command_id.clone());
    f.registry.retain_shared_budget_demand_terminal(verified(&f,terminal.clone()),c.clone()).await.unwrap();
    f.registry.retain_shared_budget_demand_terminal(verified(&f,terminal),c.clone()).await.unwrap();
    assert_eq!(count(&f,"owner_shared_budget_demand_terminals").await,1);
    f.registry.shutdown().await.unwrap();f.registry=OwnerResourceRegistry::open_root(&f._temp.path().join("owner")).unwrap();
    let input=prepare(&f,&c,new_status).await.unwrap().input().unwrap().clone();
    assert_eq!(input.demand_digest,digest(&new));assert!(input.start.predecessor.process_digest.is_empty());
    assert_eq!((input.start.budget_observation.known_consumed_tokens,input.start.budget_observation.retained_tokens),(7,7));
    let mut fresh=next(&f,&c,"new_research_runtime").await;fresh.start_intent_id=input.start.start_intent_id.clone();fresh.predecessor=input.start.predecessor.clone();fresh.execution_budget=input.start.execution_budget.clone();fresh.budget_observation=input.start.budget_observation.clone();
    assert!(matches!(f.registry.claim_shared_budget_successor(delivery(&f,fresh)).await.unwrap(),SharedBudgetAttemptClaim::Issued(_)));
    assert_eq!(count(&f,"owner_shared_demands").await,2);assert_eq!(count(&f,"owner_shared_budget_start_intents").await,2);
    assert!(f.registry.claim_shared_budget_successor(delivery(&f,failed)).await.is_err());
    f.registry.shutdown().await.unwrap();
}

/// Start intents of one lane whose place the end of their event gave back.
async fn released_in(f:&Fixture,table:&'static str)->Vec<String> {
    f.registry.0.store.call(4096,move|db|{
        let mut rows=db.db.prepare(&format!("SELECT start_intent_id FROM {table} ORDER BY start_intent_id"))?;
        let ids=rows.query_map([],|r|r.get(0))?.collect::<Result<Vec<String>,_>>()?;
        Ok(ids)
    }).await.unwrap()
}
/// SQL run as is, with SQLite's own message on failure.
async fn store_sql(f:&Fixture,statement:String)->Result<(),String> {
    f.registry.0.store.call(4096,move|db|Ok(db.db.execute_batch(&statement)?)).await.map_err(|e|match e {Error::Sqlite(e)=>e.to_string(),e=>e.to_string()})
}
/// The event's status once it ended; it names the start the server made of
/// it, if any.
fn ended(s:&SharedBudgetDemandStatus,state:&str,runtime:Option<&str>)->SharedBudgetDemandStatus {
    let mut value=s.clone();value.state=state.into();value.runtime_command_id=runtime.map(Into::into);value
}
/// A start of this predecessor that is no event's: refused while another
/// start holds the place.
async fn manual_start(f:&Fixture,c:&SharedRuntimeCommand)->Result<SharedBudgetAttemptStartIntent,Error> {
    f.registry.prepare_shared_budget_attempt_start(enrollment(f),c.clone(),"sbsi_manual_start".into()).await
}
fn place_held(r:&Result<SharedBudgetAttemptStartIntent,Error>)->bool {
    matches!(r,Err(Error::Sqlite(e)) if e.to_string().contains("budget start place held"))
}

#[tokio::test]
async fn budget_execution_v3_a_refused_start_gives_its_place_back_when_its_message_ends(){
    let mut waiting=Vec::new();
    for state in ["expired","cancelled","head_changed"] {
        let(f,c)=synthetic().await;
        let refused=offer(&c,"refused_start",1);let s=status(&f,&c,&refused).await;
        let held=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().start.start_intent_id.clone();
        // The server refused that start (a 409 such as
        // `shared_demand_not_current`) and saved nothing for it. Until the
        // message ends it may be sent again, so it keeps its place. The next
        // message names the same predecessor; a cancelled message's comes in
        // the next Run.
        assert!(manual_start(&f,&c).await.is_err(),"{state}");
        let run=if state=="cancelled"{2}else{1};
        let mut next=offer(&c,"next_message",run);next.received_at_ms=refused.received_at_ms+1;
        if run==1 {
            let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
            assert_eq!(*saved.disposition(),SharedDemandDisposition::Pending,"{state}: the earlier message still holds the queue");
        }
        // The next read of the message shows it ended, with no start of it;
        // that read may come twice.
        for _ in 0..2 {
            f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,state,None)),c.clone()).await.unwrap();
        }
        if state=="cancelled" {f.registry.stop_shared_demand_revision(cleanup(&f,&c,1).await,1).await.unwrap();}
        let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
        if *saved.disposition()!=SharedDemandDisposition::StartPrepared {
            waiting.push(state);f.registry.shutdown().await.unwrap();continue;
        }
        let start=&saved.input().unwrap().start;
        assert_eq!(start.predecessor.command_id,c.command_id);
        assert_ne!(start.start_intent_id,held);
        assert_eq!(released_in(&f,"owner_shared_budget_start_releases").await,vec![held.clone()],"{state}: released once");
        // The place is the new start's now: no other start of this predecessor.
        let manual=manual_start(&f,&c).await;
        assert!(place_held(&manual),"{state}: {:?}",manual.err().map(|e|e.to_string()));
        f.registry.shutdown().await.unwrap();
    }
    assert!(waiting.is_empty(),"the next message waits after: {waiting:?}");
}

#[tokio::test]
async fn budget_execution_v3_a_start_the_server_may_have_made_keeps_its_place(){
    // The message's status names a start of it: the server made this start
    // and its reply was lost.
    let(f,c)=synthetic().await;
    let made=offer(&c,"made_start",1);let s=status(&f,&c,&made).await;
    let held=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",Some("sat_reply_lost"))),c.clone()).await.unwrap();
    let mut next=offer(&c,"next_message",1);next.received_at_ms=made.received_at_ms+1;
    assert_eq!(*prepare(&f,&c,status(&f,&c,&next).await).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    assert!(released_in(&f,"owner_shared_budget_start_releases").await.is_empty());
    let forged=format!("INSERT INTO owner_shared_budget_start_releases VALUES('{held}','{}')",made.demand_id);
    assert!(store_sql(&f,forged).await.unwrap_err().contains("unproven budget start release"));
    f.registry.shutdown().await.unwrap();
    // This computer holds the command issued for the start, fenced or
    // claimed: whatever the message's status says, the start keeps its place.
    for claimed in [false,true] {
        let(f,c)=synthetic().await;
        let issued=offer(&c,"issued_start",1);let s=status(&f,&c,&issued).await;
        let input=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().clone();
        let command=command_for(&f,&c,&input).await;
        if claimed {
            assert!(matches!(f.registry.claim_shared_budget_successor(delivery(&f,command)).await.unwrap(),SharedBudgetAttemptClaim::Issued(_)));
        } else {
            f.registry.fence_shared_budget_successor(cleanup(&f,&c,1).await,command).await.unwrap();
        }
        f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",None)),c.clone()).await.unwrap();
        assert!(released_in(&f,"owner_shared_budget_start_releases").await.is_empty(),"claimed: {claimed}");
        let forged=format!("INSERT INTO owner_shared_budget_start_releases VALUES('{}','{}')",input.start.start_intent_id,issued.demand_id);
        assert!(store_sql(&f,forged).await.unwrap_err().contains("unproven budget start release"),"claimed: {claimed}");
        f.registry.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_given_back_holds_no_place_after_a_budget_is_applied(){
    // A message of the plain lane ended after the server refused its start,
    // and the start gave its place back. A budget is applied, and the Agent's
    // next message comes in the budget lane, after the same process.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let refused=offer(&c,"refused_plain_start",1);
    let held=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"expired".into(),None).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held.clone()]);
    increase(&f,&c,"applied_after_the_end",50).await;
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared,"the next message waits behind a start that gave its place back");
    let start=&saved.input().unwrap().start;
    assert_eq!(start.predecessor.command_id,c.command_id);
    assert_ne!(start.start_intent_id,held);
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_gives_its_place_back_when_the_budget_lane_read_its_end_first(){
    // A plain message's start was refused, and a budget is applied while the
    // message waits. Both lanes read every saved message, and the budget lane
    // reads this one's end first; its status names no plain start.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let refused=offer(&c,"refused_plain_start",1);
    let held=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap().input().unwrap().start.start_intent_id.clone();
    increase(&f,&c,"applied_while_it_waits",50).await;
    let s=status(&f,&c,&refused).await;
    f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",None)),c.clone()).await.unwrap();
    assert!(released_in(&f,"owner_shared_start_releases").await.is_empty());
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    assert_eq!(*prepare(&f,&c,status(&f,&c,&next).await).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    // The plain lane's read of the same end, which may come twice.
    for _ in 0..2 {
        f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"expired".into(),None).await.unwrap();
    }
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held.clone()],"the plain end gives the plain start back");
    assert!(f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"cancelled".into(),None).await.is_err(),"another plain end");
    // Only the other lane's end goes beside the saved one.
    let copy=format!("INSERT INTO owner_shared_demand_second_terminals SELECT demand_id,payload,digest,ledger_revision FROM owner_shared_budget_demand_terminals WHERE demand_id='{}'",refused.demand_id);
    assert!(store_sql(&f,copy).await.unwrap_err().contains("unpaired second demand terminal"));
    let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared,"the next message waits behind a start that gave its place back");
    assert_ne!(saved.input().unwrap().start.start_intent_id,held);
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_budget_start_gives_its_place_back_when_the_plain_lane_read_its_end_first(){
    // Both lanes read every saved message, and the plain lane may read this
    // one's end first; its status names no budget start.
    let(f,c)=synthetic().await;
    let refused=offer(&c,"refused_start",1);let s=status(&f,&c,&refused).await;
    let held=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"expired".into(),None).await.unwrap();
    assert!(released_in(&f,"owner_shared_budget_start_releases").await.is_empty());
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    assert_eq!(*prepare(&f,&c,status(&f,&c,&next).await).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    // The budget lane's read of the same end, which may come twice.
    for _ in 0..2 {
        f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",None)),c.clone()).await.unwrap();
    }
    assert_eq!(released_in(&f,"owner_shared_budget_start_releases").await,vec![held.clone()],"the budget end gives the budget start back");
    assert!(f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"cancelled",None)),c.clone()).await.is_err(),"another budget end");
    assert!(store_sql(&f,"DELETE FROM owner_shared_demand_second_terminals".into()).await.unwrap_err().contains("retained second demand terminal"));
    assert!(store_sql(&f,"UPDATE owner_shared_demand_second_terminals SET digest=digest".into()).await.unwrap_err().contains("immutable second demand terminal"));
    let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared,"the next message waits behind a start that gave its place back");
    assert_ne!(saved.input().unwrap().start.start_intent_id,held);
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_budget_start_given_back_still_bars_a_plain_start(){
    // The server refuses every plain start of an Agent with an applied budget
    // (`shared_budget_execution_required`). A plain start saved after a budget
    // start of the same predecessor could only be refused, and it would hold
    // the place the budget lane's next message needs: the plain lane saves none.
    let(f,c)=synthetic().await;
    let refused=offer(&c,"refused_start",1);let s=status(&f,&c,&refused).await;
    let held=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",None)),c.clone()).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_budget_start_releases").await,vec![held]);
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    let plain=f.registry.prepare_shared_demand(proof_for(&f,&next),c.clone(),None).await;
    let plain=plain.as_ref().map(|s|s.disposition().clone()).map_err(|e|e.to_string());
    assert_eq!(plain,Ok(SharedDemandDisposition::Pending));
    assert_eq!(count(&f,"owner_shared_start_intents").await,0,"no plain start");
    let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared);
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_the_plain_lane_starts_no_message_after_a_budget_is_applied(){
    // Both lanes read every saved message. The server refuses every plain
    // start of an Agent with an applied budget, and the budget lane cannot
    // take up a message the plain lane started, so it would wait out its time.
    let(f,c)=synthetic().await;
    let o=offer(&c,"budget_message",1);
    let plain=f.registry.prepare_shared_demand(proof_for(&f,&o),c.clone(),None).await.unwrap();
    assert_eq!(*plain.disposition(),SharedDemandDisposition::Pending,"the plain lane leaves it to the budget lane");
    assert!(plain.input().is_none());
    assert_eq!(count(&f,"owner_shared_start_intents").await,0,"no plain start");
    assert_eq!(count(&f,"owner_shared_demand_decisions").await,0,"no plain decision");
    let saved=prepare(&f,&c,status(&f,&c,&o).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared,"the budget lane takes it up");
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_saved_before_a_budget_is_applied_still_replays(){
    // Two messages wait in the plain lane when a budget is applied: the first
    // has a saved start, and the second waits behind it. The saved start is
    // sent again unchanged. Once the first message has ended, the second gets
    // no plain start, and the budget lane takes it up.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let first=offer(&c,"saved_plain_start",1);
    let saved=f.registry.prepare_shared_demand(proof_for(&f,&first),c.clone(),None).await.unwrap();
    let held=saved.input().unwrap().start.start_intent_id.clone();let sent=digest(saved.input().unwrap());
    let mut second=offer(&c,"waits_behind_it",1);second.received_at_ms=first.received_at_ms+1;
    assert_eq!(*f.registry.prepare_shared_demand(proof_for(&f,&second),c.clone(),None).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    increase(&f,&c,"applied_while_both_wait",50).await;
    let replayed=f.registry.prepare_shared_demand(proof_for(&f,&first),c.clone(),None).await.unwrap();
    assert_eq!(*replayed.disposition(),SharedDemandDisposition::StartPrepared);
    assert_eq!(digest(replayed.input().unwrap()),sent,"the saved start is sent again unchanged");
    f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,first.clone(),"expired".into(),None).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held]);
    let plain=f.registry.prepare_shared_demand(proof_for(&f,&second),c.clone(),None).await.unwrap();
    assert_eq!(*plain.disposition(),SharedDemandDisposition::Pending,"no plain start after the budget");
    assert_eq!(count(&f,"owner_shared_start_intents").await,1);
    let taken=prepare(&f,&c,status(&f,&c,&second).await).await.unwrap();
    assert_eq!(*taken.disposition(),SharedDemandDisposition::StartPrepared,"the budget lane takes it up");
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_plain_retry_saves_no_start_after_a_budget_is_applied(){
    // A message started in the plain lane before the budget. Its start was
    // made and never claimed here, so the server opens a retry of it. Once a
    // budget is applied, the retry saves no plain start: it waits, as when
    // another start holds the place.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let lost=offer(&c,"retried_after_the_budget",1);
    let input=f.registry.prepare_shared_demand(proof_for(&f,&lost),c.clone(),None).await.unwrap().input().unwrap().clone();
    let mut failed=attempt(&f,&c).await;
    failed.start_intent_id=input.start.start_intent_id.clone();failed.predecessor=input.start.predecessor.clone();failed.budget_observation=input.start.budget_observation.clone();
    f.registry.fence_shared_successor(cleanup(&f,&c,1).await,failed.clone()).await.unwrap();
    increase(&f,&c,"applied_before_the_retry",50).await;
    let retry=f.registry.prepare_shared_demand_retry(proof_for(&f,&lost),c.clone(),Some(failed),1).await;
    let got=match &retry {Ok(SharedDemandRetry::Start(_))=>"a retry start".to_string(),Ok(SharedDemandRetry::Blocked(_))=>"a block".into(),Err(e)=>format!("{e:?}")};
    assert!(matches!(retry,Err(Error::Conflict)),"the retry waits, got {got}");
    assert_eq!(count(&f,"owner_shared_start_intents").await,1,"no plain retry start");
    f.registry.shutdown().await.unwrap();
}

/// The server's refusal of a plain start for the Agent's budget, as read.
async fn refuse(f:&Fixture,c:&SharedRuntimeCommand,o:&SharedDemandOffer,sent:&SharedDemandStartInput,code:&str)->Result<(),Error> {
    f.registry.release_refused_shared_demand_start(proof_for(f,o),c.clone(),sent.clone(),code.into()).await
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_refused_for_the_budget_gives_its_place_back_at_once(){
    // A message's plain start was saved before a budget was applied. Once the
    // budget is reported, the server refuses that start
    // (`shared_budget_execution_required`), and again every time; it made no
    // start of the message. The start gives its place back at once, and the
    // budget lane starts the message after the same process.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let refused=offer(&c,"refused_for_the_budget",1);
    let sent=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap().input().unwrap().clone();
    let held=sent.start.start_intent_id.clone();
    let got=refuse(&f,&c,&refused,&sent,SHARED_BUDGET_EXECUTION_REQUIRED).await;
    assert!(matches!(got,Err(Error::LocalAuthority)),"no budget is applied here: {got:?}");
    increase(&f,&c,"applied_after_the_start",50).await;
    assert!(prepare(&f,&c,status(&f,&c,&refused).await).await.is_err(),"the plain start may have been made");
    let got=refuse(&f,&c,&refused,&sent,"shared_demand_not_current").await;
    assert!(matches!(got,Err(Error::LocalAuthority)),"a refusal that can change: {got:?}");
    let mut other=sent.clone();other.start.web_search=!other.start.web_search;
    let got=refuse(&f,&c,&refused,&other,SHARED_BUDGET_EXECUTION_REQUIRED).await;
    assert!(matches!(got,Err(Error::Conflict)),"a request this computer did not save: {got:?}");
    let forged=format!("INSERT INTO owner_shared_start_releases VALUES('{held}','{}')",refused.demand_id);
    assert!(store_sql(&f,forged).await.unwrap_err().contains("unproven shared start release"));
    // The refusal, read twice.
    for _ in 0..2 {refuse(&f,&c,&refused,&sent,SHARED_BUDGET_EXECUTION_REQUIRED).await.unwrap();}
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held.clone()],"the place comes back at once");
    assert_eq!(count(&f,"owner_shared_start_refusals").await,1);
    let taken=prepare(&f,&c,status(&f,&c,&refused).await).await.unwrap();
    assert_eq!(*taken.disposition(),SharedDemandDisposition::StartPrepared,"the budget lane starts the message");
    let start=&taken.input().unwrap().start;
    assert_eq!(start.predecessor.command_id,c.command_id);
    assert_ne!(start.start_intent_id,held);
    // The Agent's next message waits behind it, in the budget lane.
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    assert_eq!(*prepare(&f,&c,status(&f,&c,&next).await).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    // Its plain end, read later, finds the place given back already.
    f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"expired".into(),None).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held]);
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_refused_for_the_budget_is_never_sent_again(){
    // A first start: after its refusal, also after a restart, the plain lane
    // leaves the message to the budget lane and has no request to send.
    let(mut f,c)={let f=fixture().await;let c=command(&f).await;(f,c)};
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let refused=offer(&c,"refused_for_the_budget",1);
    let sent=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap().input().unwrap().clone();
    increase(&f,&c,"applied_after_the_start",50).await;
    refuse(&f,&c,&refused,&sent,SHARED_BUDGET_EXECUTION_REQUIRED).await.unwrap();
    f.registry.shutdown().await.unwrap();f.registry=OwnerResourceRegistry::open_root(&f._temp.path().join("owner")).unwrap();
    let plain=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap();
    assert_eq!(*plain.disposition(),SharedDemandDisposition::Pending,"the budget lane takes it up");
    assert!(plain.input().is_none());
    let got=f.registry.shared_demand_submission(proof_for(&f,&refused),c.clone()).await.err();
    assert!(matches!(got,Some(Error::LocalAuthority)),"no request to send: {got:?}");
    assert_eq!(count(&f,"owner_shared_start_intents").await,1,"no other plain start");
    assert!(store_sql(&f,"DELETE FROM owner_shared_start_refusals".into()).await.unwrap_err().contains("retained shared start refusal"));
    assert!(store_sql(&f,"UPDATE owner_shared_start_refusals SET code=code".into()).await.unwrap_err().contains("immutable shared start refusal"));
    f.registry.shutdown().await.unwrap();
    // A retry, saved before the budget, of a message whose start the server
    // made and that never started here.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let lost=offer(&c,"retried_before_the_budget",1);
    let first=f.registry.prepare_shared_demand(proof_for(&f,&lost),c.clone(),None).await.unwrap().input().unwrap().clone();
    let mut failed=attempt(&f,&c).await;
    failed.start_intent_id=first.start.start_intent_id.clone();failed.predecessor=first.start.predecessor.clone();failed.budget_observation=first.start.budget_observation.clone();
    f.registry.fence_shared_successor(cleanup(&f,&c,1).await,failed.clone()).await.unwrap();
    let Ok(SharedDemandRetry::Start(retry))=f.registry.prepare_shared_demand_retry(proof_for(&f,&lost),c.clone(),Some(failed.clone()),1).await else {panic!("a retry start")};
    let retried=retry.input().clone();
    increase(&f,&c,"applied_after_the_retry",50).await;
    let got=refuse(&f,&c,&lost,&first,SHARED_BUDGET_EXECUTION_REQUIRED).await;
    assert!(matches!(got,Err(Error::Conflict)),"a start the server made: {got:?}");
    refuse(&f,&c,&lost,&retried,SHARED_BUDGET_EXECUTION_REQUIRED).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![retried.start.start_intent_id.clone()]);
    let again=f.registry.prepare_shared_demand_retry(proof_for(&f,&lost),c.clone(),Some(failed),1).await;
    let got=match &again {Ok(SharedDemandRetry::Start(_))=>"the retry start".to_string(),Ok(SharedDemandRetry::Blocked(_))=>"a block".into(),Err(e)=>format!("{e:?}")};
    assert!(matches!(again,Err(Error::Conflict)),"the retry waits, got {got}");
    assert_eq!(count(&f,"owner_shared_start_intents").await,2);
    f.registry.shutdown().await.unwrap();
}

/// A message whose plain start was saved before any budget was applied.
async fn saved_before_the_budget(id:&str)->(Fixture,SharedRuntimeCommand,SharedDemandOffer,SharedDemandStartInput) {
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let o=offer(&c,id,1);
    let sent=f.registry.prepare_shared_demand(proof_for(&f,&o),c.clone(),None).await.unwrap().input().unwrap().clone();
    (f,c,o,sent)
}

/// The saved first start this computer would send again for the budget.
async fn to_send(f:&Fixture,c:&SharedRuntimeCommand,o:&SharedDemandOffer)->Option<SharedDemandStartInput> {
    f.registry.shared_demand_start_for_budget_refusal(proof_for(f,o),c.clone()).await.unwrap().map(|s|s.input().clone())
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_blocked_before_it_was_made_is_sent_again_for_the_budget(){
    // The server blocked a message for its allowance before this computer's
    // start of it arrived, and made no start of it. Its saved start is sent
    // once more, unchanged, only once a budget is applied here, so that the
    // server's refusal for the budget gives its place back. A message
    // without a saved start has nothing to send, and nothing is decided.
    let(f,c,o,sent)=saved_before_the_budget("blocked_before_its_start").await;
    let mut next=offer(&c,"waits_behind_it",1);next.received_at_ms=o.received_at_ms+1;
    assert_eq!(*f.registry.prepare_shared_demand(proof_for(&f,&next),c.clone(),None).await.unwrap().disposition(),SharedDemandDisposition::Pending);
    assert!(to_send(&f,&c,&o).await.is_none(),"no budget is applied here");
    increase(&f,&c,"applied_after_the_block",50).await;
    assert_eq!(to_send(&f,&c,&o).await.map(|i|digest(&i)),Some(digest(&sent)),"the saved start, unchanged");
    assert!(to_send(&f,&c,&next).await.is_none(),"a message with no saved start");
    assert!(to_send(&f,&c,&offer(&c,"never_saved",1)).await.is_none(),"a message not saved here");
    assert_eq!(count(&f,"owner_shared_start_intents").await,1,"nothing is decided");
    refuse(&f,&c,&o,&sent,SHARED_BUDGET_EXECUTION_REQUIRED).await.unwrap();
    assert!(to_send(&f,&c,&o).await.is_none(),"refused for the budget: never sent again");
    let taken=prepare(&f,&c,status(&f,&c,&o).await).await.unwrap();
    assert_eq!(*taken.disposition(),SharedDemandDisposition::StartPrepared,"the budget lane takes it up");
    f.registry.shutdown().await.unwrap();
}

#[tokio::test]
async fn budget_execution_v3_a_plain_start_with_a_command_or_an_end_is_not_sent_again(){
    // A command issued here for the start (a claim or a fence) says that the
    // server made it; an end, or a Run stopped here, leaves nothing to send.
    for case in ["claimed","fenced","ended","stopped"] {
        let(f,c,o,sent)=saved_before_the_budget("blocked_before_its_start").await;
        let mut a=attempt(&f,&c).await;
        a.start_intent_id=sent.start.start_intent_id.clone();a.predecessor=sent.start.predecessor.clone();a.budget_observation=sent.start.budget_observation.clone();
        let now=graphs::now_ms().unwrap();a.issued_at_ms=now;a.expires_at_ms=now+20_000;
        match case {
            "claimed"=>assert!(matches!(f.registry.claim_shared_successor(attempt_proof(&f,a)).await.unwrap(),SharedAttemptClaim::Issued(_))),
            "fenced"=>{f.registry.fence_shared_successor(cleanup(&f,&c,1).await,a).await.unwrap();}
            "ended"=>f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,o.clone(),"expired".into(),None).await.unwrap(),
            _=>f.registry.stop_shared_demand_revision(cleanup(&f,&c,1).await,1).await.unwrap(),
        }
        increase(&f,&c,&format!("applied_after_{case}"),50).await;
        assert!(to_send(&f,&c,&o).await.is_none(),"{case}");
        f.registry.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn budget_execution_v3_schema116_keeps_every_place_given_back(){
    // A place an ended message gave back before the upgrade stays given back.
    let f=fixture().await;let c=command(&f).await;
    f.registry.claim_shared_runtime(proof(&f,c.clone())).await.unwrap();
    stopped(&f,&c,"stopped").await;
    let refused=offer(&c,"refused_before_upgrade",1);
    let held=f.registry.prepare_shared_demand(proof_for(&f,&refused),c.clone(),None).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_demand_terminal(cleanup(&f,&c,1).await,refused.clone(),"expired".into(),None).await.unwrap();
    f.registry.shutdown().await.unwrap();
    // The release table as schema 115 left it: a release named an end.
    // Schema 117's tables go first, as a store of schema 115 has none.
    let path=f._temp.path().join("owner/domain.sqlite3");
    let db=Connection::open(&path).unwrap();
    db.execute_batch("DROP TABLE owner_shared_stop_routes;DROP TABLE owner_shared_demand_released_bindings;DROP TABLE owner_shared_demand_reoffer_lapses;DROP TRIGGER owner_shared_demand_bindings_released;DROP TRIGGER owner_shared_demand_bindings_retained;CREATE TRIGGER owner_shared_demand_bindings_retained BEFORE DELETE ON owner_shared_demand_bindings BEGIN SELECT RAISE(ABORT,'retained demand work binding'); END;DROP TRIGGER owner_shared_start_intent_place;DROP TRIGGER owner_shared_start_releases_proof;DROP VIEW owner_shared_start_releasable;DROP TABLE owner_shared_start_refusals;
        CREATE TABLE releases_115(start_intent_id TEXT PRIMARY KEY REFERENCES owner_shared_start_intents(id),demand_id TEXT NOT NULL REFERENCES owner_shared_budget_demand_terminals(demand_id)) STRICT;
        INSERT INTO releases_115 SELECT start_intent_id,demand_id FROM owner_shared_start_releases;DROP TABLE owner_shared_start_releases;
        ALTER TABLE releases_115 RENAME TO owner_shared_start_releases;DELETE FROM hagency_store_migrations WHERE version=116;PRAGMA user_version=115;").unwrap();
    drop(db);
    let mut f=f;f.registry=OwnerResourceRegistry::open_root(&f._temp.path().join("owner")).unwrap();
    let db=Connection::open(&path).unwrap();
    assert_eq!(db.pragma_query_value::<u64,_>(None,"user_version",|r|r.get(0)).unwrap(),117);
    let parent:String=db.query_row("SELECT \"table\" FROM pragma_foreign_key_list('owner_shared_start_releases') WHERE \"from\"='demand_id'",[],|r|r.get(0)).unwrap();
    assert_eq!(parent,"owner_shared_demands","a release names its message");
    assert_eq!(schema116_record(&db),schema116_expected(),"the upgrade records this build's step");
    drop(db);
    assert_eq!(released_in(&f,"owner_shared_start_releases").await,vec![held]);
    assert_eq!(count(&f,"owner_shared_start_refusals").await,0);
    f.registry.shutdown().await.unwrap();
}

/// The name and SQL digest a store records for schema 116.
fn schema116_record(db:&Connection)->(String,String) {
    db.query_row("SELECT name,sql_sha256 FROM hagency_store_migrations WHERE version=116",[],|r|Ok((r.get(0)?,r.get(1)?))).unwrap()
}
fn schema116_expected()->(String,String) {
    use sha2::{Digest,Sha256};
    let sql=include_str!("../../migrations/118-owner-shared-start-refusals.sql");
    ("118-owner-shared-start-refusals.sql".into(),format!("{:x}",Sha256::digest(sql.as_bytes())))
}

#[test]
fn budget_execution_v3_schema116_is_recorded_by_name_and_digest(){
    // A fresh store records schema 116 as this build's file and SQL, and an
    // up-to-date store is only read when it is opened again.
    let root=tempfile::tempdir().unwrap();let state=root.path().join("domain");
    drop(crate::DomainRepository::open(&state).unwrap());
    for _ in 0..2 {
        let repo=crate::DomainRepository::open(&state).unwrap();
        assert_eq!(repo.db.total_changes(),0,"reopening writes nothing");
        assert_eq!(repo.db.pragma_query_value::<i32,_>(None,"user_version",|r|r.get(0)).unwrap(),117);
        assert_eq!(schema116_record(&repo.db),schema116_expected());
        let count:i64=repo.db.query_row("SELECT count(*) FROM hagency_store_migrations",[],|r|r.get(0)).unwrap();
        assert_eq!(count,116,"one record for each of versions 2 to 117");
    }
}

/// The budget start table as schema 114 left it: one start for each child
/// and predecessor, for good; no release rows and no second ends. Schema
/// 117's tables go first, as a store of schema 114 has none.
const SCHEMA114_BUDGET_STARTS: &str = "DROP TABLE owner_shared_stop_routes;DROP TABLE owner_shared_demand_released_bindings;DROP TABLE owner_shared_demand_reoffer_lapses;DROP TRIGGER owner_shared_demand_bindings_released;DROP TRIGGER owner_shared_demand_bindings_retained;CREATE TRIGGER owner_shared_demand_bindings_retained BEFORE DELETE ON owner_shared_demand_bindings BEGIN SELECT RAISE(ABORT,'retained demand work binding'); END;DROP TRIGGER owner_shared_budget_start_intent_place;DROP VIEW owner_shared_budget_start_releasable;DROP TABLE owner_shared_budget_start_releases;PRAGMA foreign_keys=OFF;
CREATE TABLE owner_shared_budget_start_intents_schema114 (
 id TEXT PRIMARY KEY,
 child_id TEXT NOT NULL REFERENCES owner_shared_runtime_lifetimes(child_id),
 profile TEXT NOT NULL CHECK(length(profile)=64),
 device_id TEXT NOT NULL,
 device_generation INTEGER NOT NULL CHECK(device_generation>0 AND device_generation<=9007199254740991),
 predecessor_digest TEXT NOT NULL CHECK(length(predecessor_digest)=64),
 original_runtime_digest TEXT NOT NULL CHECK(length(original_runtime_digest)=64),
 original_runtime_payload TEXT NOT NULL CHECK(json_valid(original_runtime_payload) AND length(CAST(original_runtime_payload AS BLOB))<=16384),
 input_payload TEXT NOT NULL CHECK(json_valid(input_payload) AND length(CAST(input_payload AS BLOB))<=16384),
 input_digest TEXT NOT NULL CHECK(length(input_digest)=64),
 ledger_revision INTEGER NOT NULL UNIQUE CHECK(ledger_revision>0 AND ledger_revision<=9007199254740991),
 UNIQUE(child_id,predecessor_digest)
) STRICT;
INSERT INTO owner_shared_budget_start_intents_schema114 SELECT * FROM owner_shared_budget_start_intents;
DROP TABLE owner_shared_budget_start_intents;
ALTER TABLE owner_shared_budget_start_intents_schema114 RENAME TO owner_shared_budget_start_intents;
CREATE TRIGGER owner_shared_budget_start_intents_immutable BEFORE UPDATE ON owner_shared_budget_start_intents BEGIN SELECT RAISE(ABORT,'immutable budget start intent'); END;
CREATE TRIGGER owner_shared_budget_start_intents_retained BEFORE DELETE ON owner_shared_budget_start_intents BEGIN SELECT RAISE(ABORT,'retained budget start intent'); END;
DROP TABLE owner_shared_demand_second_terminals;
PRAGMA foreign_keys=ON;PRAGMA user_version=114;";

#[tokio::test]
async fn budget_execution_v3_schema115_gives_back_the_place_an_ended_message_held(){
    let(mut f,c)=synthetic().await;
    let refused=offer(&c,"refused_before_upgrade",1);let s=status(&f,&c,&refused).await;
    let held=prepare(&f,&c,s.clone()).await.unwrap().input().unwrap().start.start_intent_id.clone();
    f.registry.retain_shared_budget_demand_terminal(verified(&f,ended(&s,"expired",None)),c.clone()).await.unwrap();
    assert_eq!(released_in(&f,"owner_shared_budget_start_releases").await,vec![held.clone()]);
    assert!(store_sql(&f,"DELETE FROM owner_shared_budget_start_releases".into()).await.unwrap_err().contains("retained budget start release"));
    assert!(store_sql(&f,"UPDATE owner_shared_budget_start_releases SET demand_id=demand_id".into()).await.unwrap_err().contains("immutable budget start release"));
    f.registry.shutdown().await.unwrap();
    // The rows the previous schema saved: the same start and end, no release.
    let path=f._temp.path().join("owner/domain.sqlite3");
    let unique_pair=|db:&Connection|->bool {db.query_row("SELECT EXISTS(SELECT 1 FROM pragma_index_list('owner_shared_budget_start_intents') l JOIN pragma_index_info(l.name) i WHERE l.\"unique\"=1 AND i.name='predecessor_digest')",[],|r|r.get(0)).unwrap()};
    let db=Connection::open(&path).unwrap();
    db.execute_batch(SCHEMA114_BUDGET_STARTS).unwrap();
    assert!(unique_pair(&db),"schema 114's unique pair");
    drop(db);
    f.registry=OwnerResourceRegistry::open_root(&f._temp.path().join("owner")).unwrap();
    let db=Connection::open(&path).unwrap();
    assert_eq!(db.pragma_query_value::<u64,_>(None,"user_version",|r|r.get(0)).unwrap(),117);
    assert!(!unique_pair(&db),"the place is the trigger's now");
    let decisions:u64=db.query_row("SELECT count(*) FROM owner_shared_budget_demand_decisions d JOIN owner_shared_budget_start_intents i ON i.id=d.start_intent_id",[],|r|r.get(0)).unwrap();
    assert_eq!(decisions,1,"the rebuilt table keeps the start its decision names");
    drop(db);
    assert_eq!(released_in(&f,"owner_shared_budget_start_releases").await,vec![held],"the upgrade gives the place back");
    let mut next=offer(&c,"next_message",1);next.received_at_ms=refused.received_at_ms+1;
    let saved=prepare(&f,&c,status(&f,&c,&next).await).await.unwrap();
    assert_eq!(*saved.disposition(),SharedDemandDisposition::StartPrepared);
    f.registry.shutdown().await.unwrap();
}
