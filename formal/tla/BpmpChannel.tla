---- MODULE BpmpChannel ----
(*
 * The message channel between the kernel and the Orin's power controller
 * (BPMP), as kernel/src/tegra234/bpmp.rs uses it.
 *
 * Replies carry no request number. So the question is: can the reply to an
 * old request, one that already timed out, be taken as the answer to a
 * newer one?
 *
 * Every access to shared memory is a step of its own, and the two sides
 * interleave freely. The kernel may give up waiting at any moment.
 *
 * The BPMP does one thing at a time: it finishes a request it has started
 * before it looks at the channel state again. That is an assumption about
 * NVIDIA's firmware, not something its interface description promises.
 *
 * Two switches turn off a rule of the client, to show that it is needed:
 *   ResetAfterTimeout  reset the channel after giving up on a reply
 *   WithdrawFirst      after asking for a reset, clear our write count before
 *                      looking for the BPMP's "ack". That "ack" can answer
 *                      an older request to reset, and the BPMP would then go
 *                      on to take the message we gave up on
 * With either FALSE, TLC must find a violation of OwnReply. CI checks
 * this for each.
 *)

EXTENDS Naturals

CONSTANTS MaxRequests, ResetAfterTimeout, WithdrawFirst

VARIABLES
    \* Shared memory
    kState,     \* our state
    bState,     \* the BPMP's state
    kWrite,     \* messages we sent
    bRead,      \* messages the BPMP took
    bWrite,     \* replies the BPMP sent
    kRead,      \* replies we took
    request,    \* number of the request in our page
    reply,      \* number of the request the BPMP's page answers
    \* The kernel
    kPc,        \* "idle", "begin", "withdraw", "reset", "clear", "wait", "take"
    kNext,      \* the state to announce once the counters are clear
    current,    \* number of the request we are waiting for
    accepted,   \* <<request, reply>> of the last answer taken, or <<0, 0>>
    \* The BPMP
    bPc,        \* "look", "act", "clear", "check", "fetch", "advance", "work", "send"
    bSeen,      \* our state as it last read it
    bNext,      \* the state to announce once its counters are clear
    bTaken      \* number of the request it is working on

vars == <<kState, bState, kWrite, bRead, bWrite, kRead, request, reply,
          kPc, kNext, current, accepted, bPc, bSeen, bNext, bTaken>>

States == {"established", "sync", "ack"}
Count == 0..(MaxRequests + 2)

TypeInvariant ==
    /\ kState \in States /\ bState \in States /\ kNext \in States
    /\ {kWrite, bRead, bWrite, kRead, request, reply, current, bTaken} \subseteq Count
    /\ accepted \in Count \X Count
    /\ kPc \in {"idle", "begin", "withdraw", "reset", "clear", "wait", "take"}
    /\ bPc \in {"look", "act", "clear", "check", "fetch", "advance", "work", "send"}
    /\ bSeen \in States /\ bNext \in States

(* What the firmware may leave: any state on either side, a reply nobody
   read, or a request still being worked on. A BPMP that says "ack" has
   cleared its counters and has no work: it takes requests only when
   "established". *)
Init ==
    /\ kState \in States
    /\ bState \in States
    /\ kWrite = 1 /\ kRead = 0
    /\ request = 0 /\ reply = 0
    /\ \/ bState /= "ack" /\ bRead = 1 /\ bWrite \in {0, 1} /\ bPc = "look"
       \/ bState = "ack" /\ bRead = 0 /\ bWrite = 0 /\ bPc = "look"
       \/ bRead = 1 /\ bWrite = 0 /\ bPc = "work" /\ bState = "established"
       \/ bRead = 0 /\ bWrite = 0 /\ bPc = "look" /\ bState = "established"
    /\ kPc = "idle" /\ kNext = "established"
    /\ current = 0 /\ accepted = <<0, 0>>
    /\ bTaken = 0 /\ bSeen = "established" /\ bNext = "established"

shared == <<kState, bState, kWrite, bRead, bWrite, kRead, request, reply>>
bpmp == <<bPc, bSeen, bNext, bTaken>>
kernel == <<kPc, kNext, current, accepted>>

---- (* The kernel *)

StartReset ==
    /\ kPc = "idle" /\ current < MaxRequests
    /\ kPc' = "begin"
    /\ UNCHANGED <<shared, kNext, current, accepted, bpmp>>

ResetBegin ==
    /\ kPc = "begin"
    /\ kState' = "sync" /\ kPc' = "withdraw"
    /\ UNCHANGED <<bState, kWrite, bRead, bWrite, kRead, request, reply,
                   kNext, current, accepted, bpmp>>

Withdraw ==
    /\ kPc = "withdraw" /\ kPc' = "reset"
    /\ kWrite' = (IF WithdrawFirst THEN 0 ELSE kWrite)
    /\ UNCHANGED <<kState, bState, bRead, bWrite, kRead, request, reply,
                   kNext, current, accepted, bpmp>>

PeerDone == bState = "established" /\ bWrite = 0 /\ bRead = 0

\* Look at the BPMP's state and decide.
ResetLook ==
    /\ kPc = "reset"
    /\ \/ /\ bState = "sync" /\ kNext' = "ack" /\ kPc' = "clear"
          /\ UNCHANGED kState
       \/ /\ kState = "sync" /\ bState = "ack"
          /\ kNext' = "established" /\ kPc' = "clear"
          /\ UNCHANGED kState
       \/ /\ kState = "ack" /\ bState /= "sync"
          /\ kState' = "established" /\ UNCHANGED <<kNext, kPc>>
    /\ UNCHANGED <<bState, kWrite, bRead, bWrite, kRead, request, reply,
                   current, accepted, bpmp>>

\* Clear our two counters, one at a time, then announce the new state.
ResetClear ==
    /\ kPc = "clear"
    /\ IF kWrite /= 0 THEN kWrite' = 0 /\ UNCHANGED <<kRead, kState, kPc>>
       ELSE IF kRead /= 0 THEN kRead' = 0 /\ UNCHANGED <<kWrite, kState, kPc>>
       ELSE /\ kState' = kNext /\ kPc' = "reset"
            /\ UNCHANGED <<kWrite, kRead>>
    /\ UNCHANGED <<bState, bRead, bWrite, request, reply, kNext,
                   current, accepted, bpmp>>

Send(from) ==
    /\ kPc = from /\ current < MaxRequests
    /\ request' = current + 1
    /\ current' = current + 1
    /\ kWrite' = kWrite + 1
    /\ kPc' = "wait"
    /\ UNCHANGED <<kState, bState, bRead, bWrite, kRead, reply, kNext,
                   accepted, bpmp>>

\* The reset is complete.
SendAfterReset ==
    /\ kState = "established"
    /\ PeerDone
    /\ Send("reset")

\* The channel is up and quiet since the last answer.
SendAgain ==
    /\ kPc = "idle" /\ kState = "established" /\ current > 0
    /\ bState = "established" /\ bRead = kWrite /\ bWrite = kRead
    /\ Send("idle")

SeeReply ==
    /\ kPc = "wait" /\ bWrite = kRead + 1
    /\ kPc' = "take"
    /\ UNCHANGED <<shared, kNext, current, accepted, bpmp>>

TakeReply ==
    /\ kPc = "take"
    /\ accepted' = <<current, reply>>
    /\ kRead' = kRead + 1
    /\ kPc' = "idle"
    /\ UNCHANGED <<kState, bState, kWrite, bRead, bWrite, request, reply,
                   kNext, current, bpmp>>

\* Give up on a reply. Without the rule, simply carry on: the old message
\* was taken or not, and the next one goes out behind it.
GiveUpWaiting ==
    /\ kPc = "wait"
    /\ IF ResetAfterTimeout
       THEN kPc' = "begin" /\ UNCHANGED <<kState, kWrite, kRead, request, current>>
       ELSE /\ current < MaxRequests /\ bRead = kWrite
            /\ request' = current + 1 /\ current' = current + 1
            /\ kWrite' = kWrite + 1
            /\ UNCHANGED <<kPc, kState, kRead>>
    /\ UNCHANGED <<bState, bRead, bWrite, reply, kNext, accepted, bpmp>>

\* Give up on a reset. The next attempt starts from the beginning.
GiveUpReset ==
    /\ kPc = "reset" /\ kPc' = "begin"
    /\ UNCHANGED <<shared, kNext, current, accepted, bpmp>>

---- (* The BPMP *)

\* Read our state. It may change again before the BPMP acts on it.
BpmpLook ==
    /\ bPc = "look" /\ bSeen' = kState /\ bPc' = "act"
    /\ UNCHANGED <<shared, kernel, bNext, bTaken>>

\* It may see the same SYNC twice, and then it starts its half again.
BpmpAct ==
    /\ bPc = "act"
    /\ \/ /\ bSeen = "sync"
          /\ bNext' = "ack" /\ bPc' = "clear" /\ UNCHANGED bState
       \/ /\ bSeen = "ack" /\ bState = "sync"
          /\ bNext' = "established" /\ bPc' = "clear" /\ UNCHANGED bState
       \/ /\ bSeen /= "sync" /\ bState = "ack"
          /\ bState' = "established" /\ bPc' = "check" /\ UNCHANGED bNext
       \/ /\ bSeen /= "sync" /\ bState = "established"
          /\ bPc' = "check" /\ UNCHANGED <<bState, bNext>>
       \/ /\ bSeen = "established" /\ bState = "sync"
          /\ bPc' = "look" /\ UNCHANGED <<bState, bNext>>
    /\ UNCHANGED <<kState, kWrite, bRead, bWrite, kRead, request, reply,
                   kernel, bSeen, bTaken>>

BpmpClear ==
    /\ bPc = "clear"
    /\ IF bWrite /= 0 THEN bWrite' = 0 /\ UNCHANGED <<bRead, bState, bPc>>
       ELSE IF bRead /= 0 THEN bRead' = 0 /\ UNCHANGED <<bWrite, bState, bPc>>
       ELSE /\ bState' = bNext /\ bPc' = "look"
            /\ UNCHANGED <<bWrite, bRead>>
    /\ UNCHANGED <<kState, kWrite, kRead, request, reply, kernel, bSeen,
                   bNext, bTaken>>

\* Is there a message?
BpmpCheck ==
    /\ bPc = "check"
    /\ bPc' = (IF kWrite /= bRead THEN "fetch" ELSE "look")
    /\ UNCHANGED <<shared, kernel, bSeen, bNext, bTaken>>

BpmpFetch ==
    /\ bPc = "fetch" /\ bTaken' = request /\ bPc' = "advance"
    /\ UNCHANGED <<shared, kernel, bSeen, bNext>>

BpmpAdvance ==
    /\ bPc = "advance" /\ bRead' = bRead + 1 /\ bPc' = "work"
    /\ UNCHANGED <<kState, bState, kWrite, bWrite, kRead, request, reply,
                   kernel, bSeen, bNext, bTaken>>

BpmpWork ==
    /\ bPc = "work" /\ reply' = bTaken /\ bPc' = "send"
    /\ UNCHANGED <<kState, bState, kWrite, bRead, bWrite, kRead, request,
                   kernel, bSeen, bNext, bTaken>>

BpmpSend ==
    /\ bPc = "send" /\ bWrite' = bWrite + 1 /\ bPc' = "look"
    /\ UNCHANGED <<kState, bState, kWrite, bRead, kRead, request, reply,
                   kernel, bSeen, bNext, bTaken>>

Kernel == StartReset \/ ResetBegin \/ Withdraw
          \/ ResetLook \/ ResetClear \/ SendAfterReset
          \/ SendAgain \/ SeeReply \/ TakeReply \/ GiveUpWaiting \/ GiveUpReset
Bpmp == BpmpLook \/ BpmpAct \/ BpmpClear \/ BpmpCheck \/ BpmpFetch
        \/ BpmpAdvance \/ BpmpWork \/ BpmpSend

Next == Kernel \/ Bpmp
Spec == Init /\ [][Next]_vars

---- (* What must hold *)

(* The kernel only ever takes the answer to the request it is waiting for. *)
OwnReply == accepted[1] = accepted[2]

(* Not a rule but a check of the model: expected to be violated, which shows
   that a request sent after a timeout can be answered. *)
NeverAnswered == accepted[1] < MaxRequests

====
