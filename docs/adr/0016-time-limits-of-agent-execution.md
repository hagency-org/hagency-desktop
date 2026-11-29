# ADR 0016: Time limits of Agent execution, the daemon's side

- Date: 2026-11-26
- Status: Accepted. The table at the end says what is implemented.
- Scope: Hagency Desktop and its embedded Hagency Client. The rules themselves
  are kept in one place, in `hagency-server`:
  [Time limits of Agent execution](https://github.com/hagency-org/hagency-server/blob/main/docs/design/hagency-time-limits.md).
  This record says what they mean for the owner daemon and for the room.

## Context

The server hands an owner's computer authority that ends by itself: a session,
leases for its Agents, commands to start a process, tickets, activity leases.
Each end had a number of its own, and three failures in production came from
the way they met. The last one is the one people saw: a message sent to two
Agents was answered by one, and under it stood "This message was not
processed; it will not retry automatically", with no word on which Agent and
nothing to press.

## Decision

The daemon follows the rules of the server's document. For the daemon they
come to this:

1. **A lease ends when the server's lease ends.** What the daemon holds
   follows the session's authorization window, up to two minutes: on main,
   the session and an Agent's execution lease. The activity lease of a
   working process is 30 seconds on main, whatever the window, and never
   past the session's end; that it follows the window too is in review
   (Desktop #243 and #251, server #97).
   What it is offered (a start, a ticket, a command from a poll) has 30
   seconds and is offered again when missed. The daemon's local session bounds
   one request, never the run it belongs to.
2. **Renew early.** An Agent's execution lease is renewed every 5 seconds, or
   after half of what is left when that is sooner. The access token is
   refreshed as soon as a proof has lost 10 seconds of the window (at most
   once a minute for that reason) and always when a proof has 20 seconds or
   less left, so the lead stays near the window.

   The activity lease of a working process, in review (Desktop #243 and
   #251): renewed ten seconds after its grant, no later than twenty seconds
   before its end and no sooner than five seconds after its grant; a lease
   of twenty seconds or less is renewed half-way through. Its end is the
   earlier of the end counted from the request and the end on this
   computer's wall clock.
   All four drivers of a process take that moment from one function,
   `io::renewal_moment`. Main still renews it once, when 20 seconds of it
   are left, and the Claude driver when 15 seconds of a 30-second lease are
   left.
3. **A check that cannot be made is not a refusal.** Every failed step is
   decided, not asked, or without an answer, and that is worked out in one
   place. Only a decided failure ends work. The other two wait and ask again,
   and a wait keeps no local session between attempts.

   The Matrix sign-in is a protocol of its own, and the daemon's custody of
   it sorts its failures where they happen. A decided one ends the session:
   the homeserver refusing the token as unknown or missing; a session that
   holds no refresh token, or whose client the sign-in server has not
   registered or not signed in; the sign-in server refusing the refresh
   (an invalid grant, an invalid client, or a client it does not allow); a
   sign-in of another account or device; or a sign-in server that is not
   this server's. A timeout, or any other failure, is without an answer and
   waits.

   A refusal ends no more than its own message. The daemon saves each start
   of an Agent's process before it asks for it, and a saved start holds the
   place after the process it follows for the rest of the allowance period.
   The server may still make that start, so it is the one start the daemon
   asks for after that process; the server makes no second one either. When
   the server refused a start, the first one of a message or one that runs
   it again, and the message then ended (it waited out its time, it was
   stopped, or it was ended because the Agent had moved on), the start gives
   that place back as soon as the daemon reads the end, and the Agent's next
   message starts. It gives it back only when the message's status names no
   start the server made from it and this computer holds no command issued
   for it; the server starts nothing for a message that ended. Until the
   message ends, a refused start keeps its place and is sent again
   unchanged, unless the server refused it for the Agent's applied budget
   (below). An Agent with an applied budget gives the place back the same
   way, and a start that gave its place back before the budget was applied
   holds none after that. The daemon reads a message's status in
   both protocols, the budget one and the one before it, and each names only
   the starts of its own protocol. It keeps the end each one shows, so a
   start of either kind gives its place back whichever end it read first.
   The starts of an Agent with an applied budget have no allowance period:
   one that does not give its place back holds it for as long as the
   Agent's reservation lasts.

   The daemon decides no new start in the protocol before the budget, first
   or retry, for an Agent this computer has applied a budget to, also when
   that protocol offers the message, and it starts no such Agent in that
   protocol for no message either. A message that comes before the budget
   is reported waits for the report, which this computer sends right after
   applying the budget. A start decided before the budget was applied is
   still sent. Once the budget is reported, the server refuses it
   (`shared_budget_execution_required`), and refuses it again every time,
   since an applied budget stays applied. It looks for a start of the
   message that it made before it reads the budget, so the refusal also
   says that it made none. The daemon keeps that refusal, with the start
   and the digest of the request it answered, and the start gives its place
   back at once and is never sent again. A message whose first start was
   refused is then taken up by the budget protocol, as if no start had been
   decided for it. A message whose retry was refused has a start the server
   made, so the budget protocol ends it, and the retry holds no place a
   later message needs. No other refusal gives a place back before its
   message ends: the server's other refusals of a start can change from one
   try to the next, or name a start it made.

   In review (Desktop #270): the start of a turn, the request that has the
   server record that a message's work began, is asked again within its
   process when it gets no answer. On main it is asked once, and a start
   without an answer leaves the message unknown, so its sender has to send
   again a message that never ran. It is asked under the attempt that the
   store gives out once per message, after it has saved that the start was
   asked for. When an ask gets no answer, the same attempt asks again, at
   most three more times and two seconds apart, each time under a fresh
   proof of the lease in force then, and never once the lease has ended on
   either clock or 20 seconds after the first ask.

   No driver renews the lease while the start is asked and its call is
   issued. A renewal moves the lease's epoch, on the server and on this
   computer, and the start is taken and its call issued under one epoch:
   the server refuses an ask made under the epoch a renewal replaced
   (`shared_activity_expired_or_changed`, a decided refusal), and the store
   does not issue the call for a start answered under it. A renewal beside
   the start therefore ended a message that never ran without its turn, or
   left it unknown when the server had recorded the start. The Codex
   driver renews only between its steps. The Claude and Octos drivers,
   which renew beside their other steps, hold the renewal across the start
   and its issue, and make it first when it is already due, so that the
   start begins with a renewal's margin. While the renewal is held, the
   start is not asked again past the latest moment of that renewal: twenty
   seconds before the lease's counted end, or, for a lease too short for
   that, its renewal moment. Asked to the counted end, a late answer would
   come with the renewal long due and seconds of the lease left, and a
   start the server had just recorded would fail if that renewal did not
   finish in time. So the asks hold the renewal up by one ask at most, as
   the single ask did: an ask begun just before that moment finishes first,
   within its 15-second request timeout, as any request under way does.

   The server answers a start it recorded before with `newlyStarted:
   false`. The daemon takes that answer only after an ask of the same
   attempt got no answer, issues the call for it once, and saves that it
   came after such an ask. To a first ask it is a replay, and the message
   stays unknown. This cannot run a turn twice: only the process that holds
   the attempt can ask with it, the server takes a start only under that
   process's activity lease, a restart is a new process that is given no
   attempt for the same message, and the turn is sent only by the call
   issued for an answer the store took. It rests on one rule of the
   server: while the lease is live and an ask is unanswered, nothing moves
   the work past started. An owner's stop, the sweep of ended leases, a new
   period and a retired budget each end the activity or fence the work, and
   the server refuses the next ask for that before it says whether the
   start is new. Such a refusal ends the run as any refusal does, and does
   not say that the work never began, so the message stays unknown to this
   computer. No code here reads a refusal as "not started": that the work
   never began is the server's own record, which it answers with
   `shared_work_definitively_not_started`. When the asks run out or the
   lease ends, the message is unknown, as on main.

   In review (Desktop #246): an owned Agent's own steps and the session's
   renewal are read by the same rule. A refusal this computer makes itself
   is decided and says why: a reply's authorization with no time, which a
   computer whose clock is behind reads as longer than any the server
   issues, ends the run as `execution_clock_behind` instead of being asked
   again until the lease is gone, and the Agent's panel then says that this
   computer's clock is wrong and what to change (#255). A lease with no time
   is not refused for that (Known bounds). An answer that
   does not carry the server's code is not a decision, so a 401 or 403
   without one no longer signs the owner out; the proof in hand is kept and
   the renewal asked again.

   The start of an owned Agent's turn is asked once on main, and any failure
   that is not a decision ends the turn as unknown, even one that never left
   this computer (no proof of the device to send it with, no connection). In
   review (Desktop #246) it follows the rule of a pooled turn's start
   (Desktop #270): asked again with the same execution id while an ask
   decides nothing, at most three more times, 2 seconds apart, within 20
   seconds of the first ask and not once the runtime has stopped at the end
   of its lease, each time with the device's proof as it is then. A failure
   before anything was sent (`execution_not_sent`) is asked again and marks
   nothing. An ask that was sent and got no answer marks the attempt, and
   the mark stays. Only after such an ask is the server's answer that the
   start is not new (`newlyStarted: false`) taken as that ask's record, and
   the turn runs; on a first ask that answer keeps the turn from running, as
   on main. After a marked ask, a refusal leaves the turn unknown: the
   device path has no answer that says a start was never made, and the
   checks that refuse a repeat (an owner's stop, the lease, the room) come
   before the server reads the execution id. The mark is kept in memory
   only. A restart turns every attempt it finds prepared or running unknown
   before it asks anything, and the ledger makes an execution id only for a
   message just acknowledged, so no later process asks with that id or takes
   such an answer for it.

   A renewal that the server refuses for a reason of the request, not of
   the session, keeps the proof in hand to its end too: the server still
   trusts that proof. The server makes such a refusal only for a request it
   cannot read, one that reaches no route of it, or a fault of its own
   configuration, and it answers the same every time it is asked. On main
   the renewal is then asked again every second for as long as it is
   refused. In review (Desktop #246), once the proof in hand has ended, the
   same refusal ends the session as a refusal of the session does: a
   session shared with the Matrix sign-in is resumed with a fresh proof,
   and any other one asks for a sign-in.

   In review (Desktop #246), a renewal of the session whose answer, by the
   server's date, shows this computer's clock ahead of the server's by the
   whole window, which no wait puts right, is decided too, as
   `execution_clock_ahead`; on main it is refused as unavailable and asked
   again every second. In review (Desktop #246), every step that needs the
   session's proof reports it so, with status 409, where most of them
   reported a sign-in lost. In review (Desktop #246), the session is kept
   and not asked again for 30 seconds unless the clock is set meanwhile, an
   Agent's run ends with that code, and its panel says that the clock is
   ahead and what to change.

   In review (Desktop #251): a refusal caused by this process's own renewal
   counts as not asked. The Claude and Octos drivers renew an Agent's
   activity lease beside the steps before its turn: the poll, the binding,
   the acknowledgement and the context. Each renewal moves the lease's
   epoch, and the server takes these steps only under the epoch in force
   (`shared_activity_expired_or_changed`). So a step is refused when a
   renewal is applied while it is under way. It is also refused when it
   goes out under the epoch of a renewal that the server applied but whose
   answer this computer had not yet taken. Such a step is asked again after
   its gap, under a fresh proof, when that proof carries a later epoch.
   When the epoch has not moved, an owner's stop or the sweep of ended
   leases refused it, and the refusal is decided. The server answers these
   steps a second time with what it answered the first time, so asking
   again is safe. The start of a turn is not asked again this way: no
   renewal runs beside it (#270).
4. **The end of a lease is the server's.** The daemon holds it two ways:
   counted from the moment it sent the request, with the time the server put
   in its answer, and read against its wall clock, which keeps running while
   the computer sleeps (the counted time does not). The earlier of the two
   ends the lease. The wall clock may only end a lease early: it extends none
   and refuses none.

   The same holds for each command the server offers for a managed Agent:
   the start of its process (the first one, and each one after it, before
   and under an applied budget), the check of its Matrix account, the start
   of its runtime in the protocol before shared execution, its reservation,
   a project's reservation of capacity, a raise of its budget and the
   renewal of its period. The store checks a command when it is delivered
   and again in the transaction that takes it, against two ends: the end
   of its delivery, counted from the request that fetched it with the time
   in the server's answer, and the command's own end (`expiresAtMs`) on the
   wall clock. The earlier one ends it. The time the server issued it
   (`issuedAtMs`), written with the server's clock, is never read against
   this computer's, so a computer whose clock is behind takes a fresh
   command for the whole of its delivery, and a clock ahead only ends one
   early. The checks are in the store's `managed_agents/custody/`
   (`shared_execution/claim.rs`, `shared_execution/attempt.rs`,
   `shared_execution/budget_attempt.rs`, `matrix_check.rs`, `runtime.rs`
   and `budget/writer.rs`), in `managed_agents/reserve.rs` and
   `managed_agents/periods.rs`, and in `capacity.rs`.

   A reservation is not refused for the start of its grant's period either.
   The server offers an Agent's reservation, and a project's reservation of
   capacity, only inside its grant's period on its own clock. A grant this
   computer made for its current period started before any command under
   it, so the store does not check that start. A pool's renewal is made
   ahead of its period, and the store counts capacity under it only from
   its start on this clock, so a reservation under a renewal that arrives
   before then waits: the store answers that it is busy, saves nothing, and
   takes the command when the server offers it again after its delivery has
   lapsed. The commands of the coordinator protocol that the store checks
   itself, an Agent's stop, start, retirement, cleanup or rename and a
   project's setup, do not read their issue time against this computer's
   clock either.

   In review (Desktop #246): an Agent's execution lease and the
   authorization of each reply of an owned Agent are counted from their
   request with the answer's date, and the session's proof is held against
   both ends, so a proof slept through is not used for its last awake
   seconds. An owned Agent's run whose execution lease the wall clock ended
   while its counted end still lay ahead, as after a sleep through it or a
   clock set forward, ends as `execution_lease_elapsed`; on main it ends as
   `device_transport_unavailable`, as if the server could not be reached.
   The service starts it again either way. Whether the token needs
   refreshing is decided on the end the server counted, not on what the
   wall clock left of it. Counting takes the
   time in the answer's `Date` header, which the server process or a proxy
   in front of it writes, against the end the server wrote from its database
   clock: it assumes the two clocks agree to within a second.

   An answer to a renewal of the session that comes without the date,
   behind a proxy that drops it, cannot show a window longer than the
   default one, nor tell it from a clock that is behind. On main its proof
   is refused once it reads longer than the default window, and the renewal
   asked again every second. In review (Desktop #246), it is not refused but
   held to 30 seconds from the moment its request went out: the server
   counts the window it gave from when it handled the request, which is
   later, so the proof ends here before it ends there. In review (Desktop
   #246), until an answer carries the date again, every renewal asks for 30
   seconds only, under both headers, which a server that grants what is
   asked gives, and the next dated answer asks for the longer window again.
   A sign-in asks for no longer window, and its server gives the default
   one, but without the date a computer whose clock is behind reads that
   one as longer too. On main a sign-in refuses such a proof, so behind
   such a proxy a computer whose clock is more than a second behind cannot
   sign in at all. In review (Desktop #246), a sign-in, and the restore of
   a session, read their proofs as a renewal does: an undated one that
   reads longer than the default window is held to 30 seconds from its
   request.

For the room:

5. **A message that ended without a turn says for which Agent.** When a
   message went to several Agents, the notice has a line for each one that
   has something to say, with its name. An Agent that did not process the
   message is named even when it was the only one, when the status gives
   its Matrix ID. A row without one has a line without a name, and nothing
   is offered for its Agent, which no new message could mention. A message
   that arrived while its Agent was stopped tells its sender that the Agent
   is stopped and that the message can be sent again once it runs (rule 6),
   and anyone else that the Agent is paused; from a server that does not
   say why a message is not offered, its sender reads that too. Once the
   Agent runs again, its sender reads that the Agent did not process it.
6. **Its sender can send it again.** "Send again" sends the same message as a
   new one, in the same thread, that mentions only the Agents it is offered
   for when it is pressed: those that did not process it and that this
   window has not sent it again to. An Agent whose own end comes later is
   offered on its own then. An Agent that already answered is not asked
   twice. The first message stays as it ended.

   The server decides where it is offered, and says so for each Agent in the
   message's status. It offers it for a message that ended without a turn:
   one that waited out its time, one that was stopped while it waited or
   arrived while the Agent was stopped, one whose start failed for good (an
   Agent with an applied budget included, whose protocol tries no start
   again), one whose start its computer did not report on in time and that
   ended as never started, one that was waiting when its Agent's executor
   ledger was replaced (these two since server #119), and one whose process
   ended before the turn began. It offers it only to the message's sender,
   and only while the Agent is in the room and has not been stopped. A
   message that waits for the Agent's allowance is not offered while it
   waits: its notice says so, and shows the Agent's manager, or its pool's
   administrator, the pool request that would let it go on; once the
   message has ended, the notice shows neither. When it has
   waited a day, or when the allowance period turns first, the message has
   ended without a turn. It is offered like the others once a copy sent
   then could run: not while the Agent's allowance is still used up, nor,
   in the same period, while the budget that held the message is still the
   one applied. Until then its notice says why (below). Nor is it offered
   for a run whose outcome is unknown, which may have acted or cost
   something and has its review instead, nor for a message that is still
   waiting. The review of the original task records is shown only to a
   reader whom the status allows to read them (`viewerCanReview`: the
   Agent's manager, or the administrator of its project or pool); anyone
   else, the owner of the computer that runs the Agent included, reads who
   can review them, and from a server that does not say, every reader has
   the review as before.

   When the status says why a message that ended without a turn is not
   offered to its sender (`notOfferedBecause`), the notice says so, and
   names the Agent when the status gives its Matrix ID. The status says it
   only when no Agent a copy is sent to could run it, when a copy sent now
   would wait for the same allowance, or when it could run but for its
   Agent. For an Agent that is stopped (`agent_stopped`), the
   line says that the Agent did not process the message, that it is
   stopped, and that the message can be sent again once the Agent runs
   again. For one that runs but cannot take a new message in the room now
   (`agent_unavailable`), it says that the Agent is not available now, and
   that the message can be sent again once the Agent can take messages in
   the room again. For one whose allowance a copy would wait for as the
   message did (`allowance_spent`, server #119), it says that the Agent's
   allowance is used up, and that the message can be sent again once the
   allowance period turns or a budget is applied; for an Agent whose
   allowance has no periods (`allowance_spent_no_period`, which server #120,
   in review, adds), that it can be once a budget is applied to the Agent.
   For an Agent that will never take a new message in the room again
   (`agent_retired`, which server #120 adds too), it says that the Agent can
   no longer take messages there, and to write a new message if it is
   still needed. For an Agent the status does not name
   (`agent_unnamed`), and from a server that does not say why, the line
   stays as rule 5 has it.

   A message that the computer blocked because it could not count the
   Agent's earlier usage cannot run in that period, whatever anyone does.
   When the server ends it at once (`endReason`), its notice says so, and
   says that a copy would end the same way until the Agent's next period
   has begun, which never comes for an Agent without periods. From then on
   it is offered as any other message that ended without a turn, and when
   the status says why it is not offered, its notice says so, as above.
   When the server lets it wait out its time, its notice says that it
   cannot start and that it ends within a day.

   It is offered on the message itself, on every message the room's status
   lists that can be sent again, and the notice at the end of the timeline
   offers it for the newest message too. Both read the same status, so an
   earlier message keeps its offer when a newer one arrives, and a click on
   either sends once. The newest read of the status that lists a message,
   of the room or of one of its threads, decides whether it is offered, on
   the card and on the notice alike, and what the notice says of it: its
   lines, its hint and its button come from that one read. An older read of
   a thread does not keep an offer that a newer read of the room no longer
   makes, nor the notice's own older read a line or an offer that a newer
   read of a thread changed. A reply in a thread is offered in its thread.
   The room's timeline does not show the reply and cannot send it again, so
   the room's notice names the Agent and says to open the thread.

   It is never pressed by the program. Two devices of one person would each
   send it, and one message would become two runs.

   What is sent is the message as its sender last edited it, read from the
   room as it is shown; it is never taken from the stored first version. When
   the new message cannot be sent now (the message is not yet readable, the
   room's encryption is not confirmed, the Agent's device is not ready, or
   these steps are not all done within 30 seconds of the press), the room
   says to try again in a moment and offers it again. A message that its
   timeline has not loaded can be sent once it is, which waiting does not
   bring about: the room says to scroll to the message to send it again,
   and offers it again.
   A message that was removed cannot be sent again: the server does not learn
   of a removal, so it is offered until its sender presses once, and the room
   then says that it can no longer be sent and stops offering it until the
   app starts again. Nothing is put back into the composer, where the text
   would address every Agent it first did.

   One click sends once to each Agent: a message that was sent again to an
   Agent is not offered for that Agent again by this window, also after the
   room was left and opened again. The new message names the one it was
   sent for and the Agents it was sent to (`org.hagency.sent_again` in its
   content, encrypted with the rest in an encrypted room); one that names
   no Agents, as one sent before new messages named them, is read as sent
   to every Agent. A window that does not read the Agents, as one from
   before them, reads a new message that names them as sent to every Agent
   too: it offers less than it could, never a second copy. Every device of
   its sender reads those names from the sender's own messages: from each
   one the room's timeline, or a thread's, holds when it is opened, from each
   one that arrives later, and, for a new message that has not left the
   device yet, from the device's send queue, which keeps it across a
   restart. A device that has not read the new message (it did not load
   it, cannot decrypt it yet, or read the room only after the new message
   was removed) offers the first one again; the new message stands in the
   room for its sender to see. A new message whose sending is cancelled on
   its device before it left keeps the first one from being offered for its
   Agents by that window until the app starts again.

   The device keeps what it read apart from what was pressed on it. A press
   whose new message could not be sent now ("try again in a moment", or
   "scroll to the message") is forgotten for the Agents it was for, and the
   first message is offered for them again, unless the device has read a
   new message sent for it to them, from another device or an earlier
   press: a new message it read is never forgotten that way. A timeline
   offers nothing until it has read the new messages it starts with and
   those in the send queue, and until the room list has taken in its first
   sync since the app started. The send queue forgets a new message once
   the server has it, and only then stores it with the room's messages: one
   that the app stopped between the two, or could not store, is in neither
   place until a sync brings it. The first sync brings it while it is among
   the room's newest messages; one with more messages after it than that
   sync returns is a new message the timeline has not loaded (Known
   bounds). So neither a restart nor opening a room or a thread shows an
   offer that a new message the device already has, or that the first sync
   brings, would withdraw a moment later; only between the room list taking
   in that sync and the timeline reading it can such an offer show, for
   that moment. A new message that reaches the device later, as one that
   another device sent while this one slept reaches it with the first sync
   after the wake, withdraws an offer already shown; a press before it
   arrives sends a second one. A message is offered only while the
   timeline its new message would stand in is read: one of the room's own
   timeline only while that timeline is, also where its thread is open, and
   a reply in a thread only while its thread is.

   The server does not read that name: its status keeps offering the first
   message, and only the sender's devices stop. In an encrypted room it
   could not, because the name is inside the encrypted content, so there the
   server cannot link a message sent again to its first one, and an
   operator cannot tell it from a new request.

A server that does not yet describe each Agent of a message is read as it
always was: one line from the message's first row, in the words each state
always had, and no "Send again".

## What is left open

Whether a message whose process ended before its turn began should be run
again without anyone asking. The owner's policy says that what is confirmed
not to have run is run again. For a start that never happened it is: a
message has its first attempt and at most three more. On main, three kinds
of start are not tried again and end the message, as the server's document
says: one whose process reported and then ended before it was given the
message, any start of an Agent with an applied budget, and any start on a
computer whose daemon does not ask for retries. Work that a process was
given and accepted, and whose process then ended before the turn began, is
not run again either. Server #119 added two more ends: a start its computer
does not report on in time ends its message as never started, and a message
waiting when its Agent's executor ledger is replaced ends at once. Their
sender can send any of these messages again.

Option A, in review as Desktop #249 and server #102, runs such a message
again, whether or not its process had been given it:

- The daemon opts in. Each demand start, poll, recover and block request
  says `reoffers` while the server lists demand retries and the re-offer
  (`shared-demand-retry-v2`). The server lists the re-offer only while its
  operator has switched it on; it is off unless configured. A start is
  always sent with the bytes it was first prepared with.
- The daemon sends the stop of such a process as a request for the
  message's next retry, with its evidence that the process stopped. The
  server opens a retry only at that request, and decides by its own record
  of the turn's start: work whose turn it never recorded it takes back from
  the process and shows the retry; the stop of a turn it recorded leaves
  the message with that process. When the server shows the retry, the
  daemon releases its binding of the work and starts the retry.
- The server's decision rests on one premise about the computer: it begins
  a turn only for a record of the start made by this attempt's own asks,
  a start that the server recorded for this work under this process's
  activity lease. The daemon takes an answer that says the record was made
  now (`newlyStarted`). Where a start is asked again within its process
  (Desktop #270), it also takes an answer for a record made earlier, but
  only after an ask of the same attempt got no answer, as nothing else can
  have made that record. The daemon meets this in three
  places. The start step of shared execution (`context_io::start`, and the
  same step for an Agent with a budget) asks only with the attempt that
  the store gives out once per work, after it has saved that the start was
  asked for. The attempt lives only in the memory of the process that
  holds it. The store's issue of a shared call (`issue_shared_call`) takes
  an answer by one rule, the same for a first process and a successor: it
  must be for the same work and the same activity lease, and say that the
  record was made now, or, with #270, follow an unanswered ask of the same
  attempt. The store saves the answer before it hands the call back. The
  issued call (`SharedCallCustody`) is the only thing that sends a turn's
  text to the CLI, for Codex, Claude and Octos alike. Any other answer, or
  no answer at all, therefore leaves the call unissued: nothing reaches the
  CLI, and the work's outcome stays unknown. A store test reads the
  sources and fails when any of this changes.
- For work the process had been given, this takes a second binding of one
  message on both sides. Each side keeps the first binding as a released
  copy, and released work is never bound again.
- A message that waits for its retry ends if the daemon does not come back
  for it in time: 3 minutes after the later of the end of the grace before
  its first process is given up and the daemon's first request to run it
  again. Its block payload then says `retry_lapsed`.
- A retry the daemon prepares while the server no longer lists the
  re-offer goes out without `reoffers`, and the message's later stops are
  reported as before.
- An Agent with an applied budget keeps the behaviour of main: the server
  takes nothing back from it, and the daemon asks for no retry for it.

"Send again" is what the sender has until the owner decides.

## Known bounds

- The steps of a computer's worker pass run one after another, so a start
  that waits for its first report holds every later step for at most the
  command's start window (30 seconds).
- A start the server refused for a message it still offers keeps its place,
  and the Agent's later messages wait behind that message, until it ends: at
  the latest when it has waited a day, or when the allowance period turns.
  A start refused for the Agent's applied budget is the one exception: it
  gives its place back at once (rule 3).
- An Agent with an applied budget can also be started for no message, after
  the process it follows. No message's end shows that the server will never
  make such a start, and the server keeps no record of one it refused, so
  it never gives its place back. The daemon makes no such start: the one
  function that asks for one is built into tests only. If one were made
  and refused, every later message after the same process would wait for
  as long as the Agent's reservation lasts. Only the end of the
  reservation, or the same start sent again and made, would end the wait;
  there is no other way out.
- A reader who did not send a message that arrived while its Agent was
  stopped keeps reading that the Agent is paused after it runs again.
- A message is offered while a read of the room's status lists it. Each
  read has a scope, the room or one of its threads, and lists the 16
  newest messages its reader is shown there, each with a row for every one
  of its Agents: the reader's own messages and every message to an Agent
  whose computer is the reader's. In an encrypted room, such messages that
  wait for an outdated or absent daemon to read them count too. The cut
  falls between messages, so a message is never listed, nor offered, for
  only some of its Agents. A message that ended without a turn is no
  longer offered by a read of its scope once 16 newer messages stand above
  it there, which for the owner of a busy Agent can be soon. A read that
  does not list a message says nothing of it, so an offer that a read of
  another scope made (a thread's read lists the message its thread starts
  from) stays until a read lists the message again.
- What a device knows of messages sent again is kept for 1024 entries,
  one for each message and Agent it was sent again to. Past that, the
  oldest entries of rooms of which no timeline is read on the device are
  dropped; a room with a timeline that is read keeps all of its entries,
  so the record grows past 1024 only by the entries of the rooms whose
  timelines the device keeps (16 timelines at most, a room's
  own and its threads' together). A room offers nothing
  until a timeline of it has read its new messages again, so a dropped
  entry comes back from the timeline or the send queue before its first
  message can be offered. What does not come back is a new message that
  the timeline does not load, as on a device that never loaded it, and a
  message that could no longer be sent: it is offered again, and says so
  again when pressed.
- In review (Desktop #243 and #251): a computer whose clock is ahead holds
  what its clock leaves of each lease, and renews it by rule 2 before that
  runs out. Only a clock ahead by the whole lease loses it, and every
  process then ends at its first lease. After a sleep through a lease's
  end, the turn ends by its next renewal moment, at most ten seconds of
  awake time (plus up to three seconds while a Claude turn is
  interrupted), whether or not the server answers. On every driver, the
  lease is first read on the wall clock by every step that asks the
  server under it: its proof and renewal, the check of a room call, the
  scope of the idle pass of a turn with owner approvals, an approval's
  registration and reading, a tool's permission, the delivery of a run
  message, and the opening of the provider thread. It is also read first
  for every run control, question and answer that the host passes
  between the room and the turn. Each is refused once that clock has
  ended the lease. If the computer slept while such a request was under
  way, that request finishes first (it gives up after 15 seconds), and
  the next one is refused. From the wall-clock end on, the store refuses
  its records, those queued under an earlier proof included (the commit
  gate). On main, such a computer still
  loses as much of every lease as its clock is ahead, and ahead by the
  lease less the ten seconds to its renewal (20 seconds), no process
  outlives its first lease; and after a sleep through a lease's end, a
  turn on main runs on for the counted time that was left when the
  computer slept: 20 to 30 seconds with main's 30-second leases, and 110
  to 120 seconds with #243's two-minute leases if #251 did not land with
  it.
- A lapsed activity lease is not revived. A process whose activity lease
  ran out is ended, and a renewal that gets no answer, or that the server
  cannot check against Matrix, is asked again until the lease ends (rule
  3). So a stall of the server, of its view of Matrix or of the path to it
  that outlasts the lead the lease had when the stall began ends the
  pooled processes it covers. On main that lead is about 20 seconds under
  every window, 15 for the Claude driver: the lease is 30 seconds long and
  is renewed when 20 (15) of them are left, and a renewal that hangs uses
  up to 17 of them (below). Once the lease follows the window and is
  renewed when it has lost 10 seconds (in review, Desktop #243 and #251,
  server #97), the lead is the window less about 10 seconds: about 110
  seconds under a 120-second window. The server's document has the same
  bound ("A lapsed lease is not revived").
- On main, the answer that grants an Agent's execution lease is read without
  its time, so for that lease the wall clock is the only witness, and a
  computer whose clock is behind by more than a second is refused a
  full-length lease. In review (Desktop #246) the lease is counted from its
  request with the answer's date. Only an answer without a date, behind a
  proxy that drops it, still leaves the wall clock as the only witness,
  and on a computer whose clock is behind it reads the lease as longer
  than the server gave it. Behind such a proxy the session's renewal is
  refused on main once the server grants more than 30 seconds, and asked
  again every second; in review (Desktop #246) the session runs at the
  default window of 30 seconds instead, whatever window the server would
  grant (rule 4). The server cuts each lease to the session's end, so the
  lease asked for after a renewal of the session reads as that renewal's
  30 seconds, less the time since it, plus however far the clock is
  behind. In review (Desktop #246), a lease, and the authorization of a
  reply, read without the date are held no longer than the session's
  proof that was in hand when they were asked for. That proof ends here no
  later than the server's session does, so the lease ends here first, and
  no other device of the owner can take it over while this one still runs
  the Agent. A lease that reads longer than was asked is also held to what
  was asked, counted from its request: the server counted no more than
  that, from when it handled the request, which is later. So it is refused
  for nothing, and behind such a proxy the run goes on however far the
  clock is behind. A reply's authorization asks for no length, and one that
  reads longer than any the server issues (60 seconds and the rounded
  second) is still refused as `execution_clock_behind`, which ends the run
  and says that the clock is behind.
- A computer whose clock is behind takes the commands of its managed Agents
  for the whole of their delivery: none waits for this computer's clock to
  reach the time the server issued it (rule 4), so a pooled Agent's work
  does not depend on how far the clock is behind. Two commands still wait
  for this computer's clock to reach the start of a period, which the
  owner's calendar sets: the renewal of an Agent's period, which the store
  refuses until then (`management_access_required`), and a new Agent's
  reservation under a pool's renewal, which waits without being saved
  (`management_capacity`). The server offers each again, and the store
  takes it then. On a clock behind by some seconds, the new period begins
  here that many seconds late, plus the time until the command is offered
  again. Both commands live until their period ends, a reservation outside
  an owner's calendar for 7 days at most, so the wait loses neither. A
  reservation under an amendment that this computer took before its clock
  stepped back waits the same way. A step back of this clock across a
  period's start does two more things until the clock reaches that start
  again: the store refuses the starts of an Agent reserved in that period
  (`management_access_required`), and it refuses a raise of that Agent's
  budget for good (`authority_changed`).
- The coordinator protocol's approvals, of a project or of an Agent, and
  its top-ups are decided by the Palpo contract crate this Desktop pins
  (`palpo-hagency-contract`). That crate still refuses a command while its
  issue time is ahead of this computer's clock, and the store saves the
  refusal as the command's outcome (`authority_changed`). Nothing but its
  delegation's end bounds how long such a command lives. This costs
  nothing today: no route of this Desktop delivers the coordinator
  protocol's commands, and only the store's tests call it. Once a route
  does, a command issued by a clock ahead of this one and delivered within
  that lead is refused for good, until the crate changes.
- An Agent's execution lease that its daemon did not release stays with
  that daemon for up to 120 seconds from its last renewal. The same device
  under the same sign-in takes it back at once. Another device, or this one
  after a new sign-in, has to wait for it: on main a room's restore gives up
  after 35 seconds and the service tries again later; in review (Desktop
  #246) it waits up to 125 seconds, and a daemon that stops sends its
  release up to four times within 15 seconds while it gets no answer.
- A request to the server is given up after 15 seconds, 10 of them for
  connecting, whatever the window. A renewal that hangs that long, and the
  2 seconds before it is asked again, use 17 seconds of its lease: a
  30-second lease renewed with 20 seconds left has 3 seconds for one more
  try, and one renewed later has none; under a 120-second window about six
  tries fit. The window is the tolerance for a server that does not answer;
  the timeouts are not scaled to it.
- The daemon keeps at most 16 local sessions, each used again while 30 of its
  60 seconds are left, and its bridge serves at most 64 managers.
- The daemon's store only moves forward. Every store migration raises the
  store's schema version, and a build that finds a newer store than it knows
  refuses to open it ("state format is corrupt or newer than this
  binary"): no Agent on that computer runs again until a build at least as
  new is installed. A host is rolled back by a newer build that undoes the
  change, never by installing an older one. A store migration has two
  numbers: the one its file name starts with, which pull requests use, and
  the schema version it raises the store to, which the store's messages
  use ("store migration N" below). They need not be equal, and for the
  recent migrations the file's number is two higher; this record gives
  both. #252's, #256's and #259's place records (files 116, 117 and 118,
  schema versions 114, 115 and 116) are such steps, and so is every store
  migration in review here. A store migration is known by its file name and
  the SHA-256 of its SQL, not by its number alone. The store records both
  for each migration it runs, and every start compares them with the
  build's own list. A store that ran another build's migration of the same
  schema version, such as an earlier draft's, is refused by name ("store
  migration N was made by another build") before any later migration runs
  over it.
  A store from before these records takes the build's own for the versions
  it has, once: released builds come from the main branch, where a
  migration's number, name and SQL never change once it lands. A store
  that a draft build migrated must not be opened by a later release. Since
  Desktop #261 the release refuses it by name wherever the draft's step
  differs from its own, and no Agent on that computer runs until the store
  is replaced. A store migrated by a draft build from before #261 has no
  records and cannot be told apart: the release takes its own steps for
  the draft's. A build from a draft pull request therefore runs only on a
  daemon home made for it and thrown away afterwards.

## Bringing a longer window into service

The window is a longer end, so the server's rule of readers before writers
applies: it is granted only to a computer that can hold it. Every renewal of
the session asks for the window under two headers, with the same value, two
minutes: `x-hagency-authorization-window-v2-ms` and the older
`x-hagency-authorization-window-ms`. Sending the v2 header also says that
the computer keeps one local session for each server session, as every
build since Desktop #239 does. A build that makes one local session per
call reaches its limit of 16 under a longer window and refuses its own
calls, so a server that knows the v2 header grants more than 30 seconds
only to a renewal that carries it. A server from before that change reads
the older header and grants the window to it; this build still sends it for
that reason.

- A computer that does not send the v2 header (0.5.0-rc.19, and every build
  before this change) is granted the default window, 30 seconds, by a
  server that knows the v2 header, whatever window that server is
  configured to grant. It runs as it did before the window was raised.
- The server's change and this one can land in either order, and neither
  order grants the window to a computer that cannot hold it. This change
  alone changes nothing: a server without the server's change reads the
  older header as before. The server's change alone changes nothing for a
  build that sends the v2 header. A build from Desktop #239 up to this
  change, none of which was released, shares its local session but does
  not say so, and is granted 30 seconds by such a server until it is
  updated.
- The window is raised, in the server's configuration, only on a server
  that has the change; until then a computer that still makes one local
  session per call would be granted it too. It takes effect as each
  session is next renewed, for each computer that sends the v2 header.
  Lowering it again shortens nothing that was given (the server's rule 2).

## State

"Implemented" means merged into the main branch. Which release carries a
point is in the release notes. Pull requests named "in review" are open.

| Point | State |
|---|---|
| 2. Token refresh ahead of the expiry; one local session shared between calls | implemented |
| 2. One renewal moment for the activity lease, in all four drivers | in review (Desktop #243 and #251) |
| 3. A step before the turn that this process's own renewal got refused is asked again under the later epoch | in review (Desktop #251) |
| 5, 6. The notice names the Agent and offers "Send again", and so does each message that can be sent again | implemented (Desktop #244, #245, #248; server #99); the name and the button need a server whose status names the Agent of each row and says whether the message can be sent again |
| 3. Three classes of failure | in review (Desktop #242, #247; an owned Agent's steps and the session's renewal: #246). The server's list of the 503 answers that are decisions is pinned by tests (server #101) |
| 3. A refused start gives its place back when its message ends | implemented (Desktop #252); for an Agent with an applied budget, implemented (Desktop #256) |
| 3. A message whose process ended before its turn began is run again (option A, "What is left open") | in review (Desktop #249, server #102), waiting for the owner's decision |
| 3. No new start in the protocol before the budget for an Agent with an applied budget; a start the server refused for that budget gives its place back at once | implemented (Desktop #259) |
| 3. The start of a turn without an answer is asked again within its process, at most three more times; `newlyStarted: false` is taken only after an ask of the same attempt got no answer | in review (Desktop #270) |
| 1. Leases follow the server's lease | Agent execution leases do. A session's end only grows, and an Agent is fenced only when its session is revoked (server #98, #103); each fence is recorded with its reason (server #100). Activity leases follow the window in review (Desktop #243, server #97). What is offered keeps 30 seconds |
| 4. The wall clock only ends a lease early | holds for a ticket, a start window and every command of a managed Agent, none of which is refused for a clock behind (Desktop #268; for a grant's period start and the coordinator protocol's own checks, Desktop #271); a period's renewal, and a reservation under a pool's renewal, still wait for their period's start on the wall clock. Not yet for the session's proof, whose wall-clock end is in review (Desktop #246). For the activity lease it is in review (Desktop #243 and #251); on main the store still refuses an activity lease that reads longer than allowed by the wall clock, which a slow clock makes of every fresh lease. The Agent execution lease, the authorization of an owned Agent's reply and the session's proof: in review (Desktop #246) |
| 1. The window is asked for under the header that a server granting more than 30 seconds reads (`x-hagency-authorization-window-v2-ms`), and under the older one | implemented (Desktop #262, server #110); that server grants builds that send only the older header 30 seconds |
| 6. One click: a new message read on the device is kept apart from a press there, which a failure that another try can fix takes back; a timeline offers nothing before it has read the new messages it starts with and its send queue; the record keeps 1024 messages; the notice says why a message that ended without a turn is not offered | implemented (Desktop #263); the reasons need a server whose status sends `notOfferedBecause` (server #112) |
| 6. The review of original task records only for a reader who can read them; anyone else reads who can | implemented (Desktop #264, #267); needs a server whose status sends `viewerCanReview` (server #112) |
| 6. The notice says why a message held by the allowance is not offered after its end (`allowance_spent`), reads why a message is not offered before the end of a block on usage, and offers what the newest read offers; a message its timeline has not loaded says to scroll to it; a press has one 30-second deadline | implemented (Desktop #267); `allowance_spent` needs a server whose status sends it (server #119) |
| 6. One click per Agent: a new message names the Agents it was sent to, and its first message stays offered for the others; nothing is offered before the room list's first sync since the app started; the notice's lines, hint and button come from the newest read that lists its message; a line for an Agent that will never take messages in the room again (`agent_retired`) and one for an allowance without periods (`allowance_spent_no_period`) | in review (Desktop #273); the two lines need a server that sends those values, in review (server #120) |
| 3, 4. A session's proof renewed without the server's date is held to 30 seconds from its request, and renewals ask for 30 seconds under both headers until a dated answer comes; a clock ahead of the server's by the whole window is decided and named (`execution_clock_ahead`) at every step that needs the session's proof | in review (Desktop #246) |
| 3. An owned Agent's turn start is asked again with the same execution id while an ask decides nothing, and an answer that it is not new is taken only after an ask of the same process got no answer | in review (Desktop #246) |
| 3, 4. A sign-in reads a proof without the date as a renewal does; an execution lease or a reply's authorization without the date is held to the session's proof, and a lease to what was asked, so no lease is refused for a clock behind; a renewal refused for a reason of the request ends the session once the proof in hand has ended; a run whose lease the wall clock ended early is named (`execution_lease_elapsed`) | in review (Desktop #246) |
