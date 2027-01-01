---- MODULE AuditExport ----
\* SmallAIOS resident SPSC audit-export handoff (design D16).
\* SPDX-License-Identifier: Apache-2.0
\*
\* Resident records carry payload bytes plus framing cost. Dispatch copies a
\* contiguous prefix without removing the originals; retry drops only that
\* copy. Success acknowledges records only after abstract proof verification
\* and durable-state persistence, then removes any surviving resident prefix.
\*
\* "shipped" records locally acknowledged verified exports, not every server
\* execution. An ambiguous network failure may have executed remotely before
\* retry: this model does NOT prove exactly-once server execution. Cryptographic
\* verification and filesystem durability are abstract preconditions here.
\* Produce is one atomic action. Its enabledness proves admission cannot wait
\* for the consumer at this abstraction, not low-level SPSC atomic correctness,
\* wait-free machine instructions, scheduler fairness, or a latency bound.

EXTENDS Naturals, Sequences, FiniteSets

CONSTANTS
    MaxRecords,
    BufferCap,
    BatchSize,
    MaxPayloadBytes,
    FrameBytes

ASSUME /\ MaxRecords \in Nat \ {0}
       /\ BatchSize \in Nat \ {0}
       /\ FrameBytes \in Nat \ {0}
       /\ MaxPayloadBytes \in Nat \ {0}
       /\ BufferCap \in Nat \ {0}
       /\ MaxPayloadBytes + FrameBytes <= BufferCap

VARIABLES
    enabled,       \* tap attached; independent of worker/RPC progress
    halted,
    produced,      \* last monotonically offered record ID
    accepted,      \* IDs admitted while the tap was enabled
    skipped,       \* IDs offered while the tap was disabled
    buffer,        \* resident record sequence, each with id and payload bytes
    inFlight,      \* sole RPC's copied prefix; originals may since be evicted
    rpcState,      \* idle -> issued -> verified -> persisted -> acknowledged
    shipped,       \* SEQUENCE of locally acknowledged IDs, never a set
    dropped        \* evicted/discarded originals; may later be acknowledged

vars == <<enabled, halted, produced, accepted, skipped, buffer, inFlight,
          rpcState, shipped, dropped>>

RecordIds == 1..MaxRecords
RecordDomain == [id : RecordIds, bytes : 1..MaxPayloadBytes]
Ids(sequence) == {sequence[i].id : i \in DOMAIN sequence}
IdSequence(sequence) == [i \in DOMAIN sequence |-> sequence[i].id]
SequenceSet(sequence) == {sequence[i] : i \in DOMAIN sequence}
Increasing(sequence) ==
    \A i, j \in DOMAIN sequence : i < j => sequence[i] < sequence[j]

RECURSIVE ByteCost(_)
ByteCost(sequence) ==
    IF sequence = <<>> THEN 0
    ELSE Head(sequence).bytes + FrameBytes + ByteCost(Tail(sequence))

\* All admitted frames fit individually by the parameter assumptions. Evict
\* as many oldest originals as necessary, regardless of an outstanding copy.
RECURSIVE MakeRoom(_, _)
MakeRoom(sequence, required) ==
    IF ByteCost(sequence) + required <= BufferCap THEN sequence
    ELSE MakeRoom(Tail(sequence), required)

Init ==
    /\ enabled \in BOOLEAN
    /\ halted = FALSE
    /\ produced = 0
    /\ accepted = {}
    /\ skipped = {}
    /\ buffer = <<>>
    /\ inFlight = <<>>
    /\ rpcState = "idle"
    /\ shipped = <<>>
    /\ dropped = {}

\* No consumer/halt/RPC guard: every offered record can complete atomically.
\* Nondeterministic weights cover adjacent small frames and full-capacity ones.
Produce ==
    /\ produced < MaxRecords
    /\ \E payload \in 1..MaxPayloadBytes :
        LET item == [id |-> produced + 1, bytes |-> payload]
            retained == MakeRoom(buffer, payload + FrameBytes)
        IN
        /\ produced' = produced + 1
        /\ IF enabled
           THEN /\ buffer' = Append(retained, item)
                /\ accepted' = accepted \cup {item.id}
                /\ dropped' = dropped \cup (Ids(buffer) \ Ids(retained))
                /\ skipped' = skipped
           ELSE /\ buffer' = buffer
                /\ accepted' = accepted
                /\ dropped' = dropped
                /\ skipped' = skipped \cup {item.id}
    /\ UNCHANGED <<enabled, halted, inFlight, rpcState, shipped>>

\* Batch size and timeout readiness are abstracted into "may dispatch now".
\* One outstanding RPC only. Copy the current contiguous resident prefix;
\* its originals remain charged to the resident budget while it is in flight.
CutBatch ==
    /\ enabled
    /\ ~halted
    /\ inFlight = <<>>
    /\ rpcState = "idle"
    /\ buffer # <<>>
    /\ LET take == IF Len(buffer) < BatchSize THEN Len(buffer) ELSE BatchSize
       IN inFlight' = SubSeq(buffer, 1, take)
    /\ rpcState' = "issued"
    /\ UNCHANGED <<enabled, halted, produced, accepted, skipped, buffer,
                   shipped, dropped>>

\* These transitions represent the successful verifier and durable-state
\* adapter outcomes; they do not model their cryptography or storage internals.
VerifyProof ==
    /\ inFlight # <<>>
    /\ rpcState = "issued"
    /\ rpcState' = "verified"
    /\ UNCHANGED <<enabled, halted, produced, accepted, skipped, buffer,
                   inFlight, shipped, dropped>>

PersistState ==
    /\ inFlight # <<>>
    /\ rpcState = "verified"
    /\ rpcState' = "persisted"
    /\ UNCHANGED <<enabled, halted, produced, accepted, skipped, buffer,
                   inFlight, shipped, dropped>>

\* An RPC issued before Disable may finish while disabled. Its copied bytes
\* are still available even if overflow/Disable evicted every original.
SendSuccess ==
    /\ inFlight # <<>>
    /\ rpcState = "persisted"
    /\ LET last == inFlight[Len(inFlight)].id
       IN buffer' = SelectSeq(buffer, LAMBDA item : item.id > last)
    /\ shipped' = shipped \o IdSequence(inFlight)
    /\ inFlight' = <<>>
    /\ rpcState' = "idle"
    /\ UNCHANGED <<enabled, halted, produced, accepted, skipped, dropped>>

\* No reinsertion and no spare-capacity requirement. Evicted originals stay
\* evicted; surviving originals can form a later batch with newer residents.
SendRetry ==
    /\ inFlight # <<>>
    /\ rpcState \in {"issued", "verified"}
    /\ inFlight' = <<>>
    /\ rpcState' = "idle"
    /\ UNCHANGED <<enabled, halted, produced, accepted, skipped, buffer,
                   shipped, dropped>>

\* A halt-class outcome resolves the outstanding copy. It never acknowledges
\* it, and the halted worker cannot dispatch again. Admission remains live.
SendHalt ==
    /\ inFlight # <<>>
    /\ rpcState \in {"issued", "verified"}
    /\ halted' = TRUE
    /\ inFlight' = <<>>
    /\ rpcState' = "idle"
    /\ UNCHANGED <<enabled, produced, accepted, skipped, buffer,
                   shipped, dropped>>

Disable ==
    /\ enabled
    /\ enabled' = FALSE
    /\ dropped' = dropped \cup Ids(buffer)
    /\ buffer' = <<>>
    /\ UNCHANGED <<halted, produced, accepted, skipped, inFlight,
                   rpcState, shipped>>

\* A new producer/consumer lifetime cannot overtake an unresolved old RPC.
\* Re-enabling does not acknowledge or reset a verifier halt.
Enable ==
    /\ ~enabled
    /\ inFlight = <<>>
    /\ rpcState = "idle"
    /\ enabled' = TRUE
    /\ UNCHANGED <<halted, produced, accepted, skipped, buffer, inFlight,
                   rpcState, shipped, dropped>>

Next ==
    \/ Produce
    \/ CutBatch
    \/ VerifyProof
    \/ PersistState
    \/ SendSuccess
    \/ SendRetry
    \/ SendHalt
    \/ Disable
    \/ Enable

Spec == Init /\ [][Next]_vars

TypeInvariant ==
    /\ enabled \in BOOLEAN
    /\ halted \in BOOLEAN
    /\ produced \in 0..MaxRecords
    /\ accepted \subseteq RecordIds
    /\ skipped \subseteq RecordIds
    /\ dropped \subseteq RecordIds
    /\ buffer \in Seq(RecordDomain)
    /\ inFlight \in Seq(RecordDomain)
    /\ shipped \in Seq(RecordIds)
    /\ rpcState \in {"idle", "issued", "verified", "persisted"}

ProducerNeverBlocks ==
    produced < MaxRecords => ENABLED Produce

ResidentBudget ==
    ByteCost(buffer) <= BufferCap

\* A copied RPC payload is bounded scratch space, not a second pending queue.
BoundedInFlightCopy ==
    /\ ByteCost(inFlight) <= BufferCap
    /\ Len(inFlight) <= BatchSize
    /\ (inFlight = <<>> <=> rpcState = "idle")

RecordAccounting ==
    /\ accepted \cup skipped = 1..produced
    /\ accepted \cap skipped = {}
    /\ accepted = Ids(buffer) \cup Ids(inFlight) \cup SequenceSet(shipped) \cup dropped
    /\ Ids(buffer) \cap dropped = {}
    /\ Ids(buffer) \cap SequenceSet(shipped) = {}
    /\ Ids(inFlight) \cap SequenceSet(shipped) = {}
    \* Deliberately no dropped/shipped or dropped/inFlight disjointness:
    \* overflow may remove an original that an already-issued RPC later commits.

NoDoubleShipment ==
    Len(shipped) = Cardinality(SequenceSet(shipped))

ShipmentOrder == Increasing(shipped)
PendingOrder == Increasing(IdSequence(buffer)) /\ Increasing(IdSequence(inFlight))
ShipsOnlyAccepted == SequenceSet(shipped) \subseteq accepted

DisabledStopsDispatch ==
    ~enabled => (buffer = <<>> /\ ~ENABLED CutBatch)

ReenableWaitsForOutstanding ==
    (~enabled /\ inFlight # <<>>) => ~ENABLED Enable

AcknowledgementRequiresVerifiedPersistence ==
    rpcState # "persisted" => ~ENABLED SendSuccess

HaltStopsShipping ==
    halted => (inFlight = <<>> /\ rpcState = "idle" /\
               ~ENABLED CutBatch /\ ~ENABLED SendSuccess)

Safety ==
    /\ TypeInvariant
    /\ ProducerNeverBlocks
    /\ ResidentBudget
    /\ BoundedInFlightCopy
    /\ RecordAccounting
    /\ NoDoubleShipment
    /\ ShipmentOrder
    /\ PendingOrder
    /\ ShipsOnlyAccepted
    /\ DisabledStopsDispatch
    /\ ReenableWaitsForOutstanding
    /\ AcknowledgementRequiresVerifiedPersistence
    /\ HaltStopsShipping

THEOREM Spec => []Safety

====
