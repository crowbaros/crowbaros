---------------------------- MODULE Returns ----------------------------
EXTENDS Naturals

Children == {"first", "second"}
VARIABLES working, independent, cancelled, delivery, busy, queued, sameParent, claims
vars == <<working, independent, cancelled, delivery, busy, queued, sameParent, claims>>

Init ==
    /\ working = Children /\ independent = {} /\ cancelled = {}
    /\ delivery \in {"collecting", "manual", "suppressed"}
    /\ busy = TRUE /\ queued \in BOOLEAN /\ sameParent = TRUE /\ claims = 0

Finish(c) ==
    /\ c \in working
    /\ working' = working \ {c}
    /\ delivery' = IF delivery = "collecting" /\ working' = {} THEN "ready" ELSE delivery
    /\ UNCHANGED <<independent, cancelled, busy, queued, sameParent, claims>>

Promote(c) ==
    /\ c \notin independent /\ c \notin (cancelled \cap working)
    /\ independent' = independent \cup {c}
    /\ UNCHANGED <<working, cancelled, delivery, busy, queued, sameParent, claims>>

ParentFinishes ==
    /\ busy /\ busy' = FALSE
    /\ UNCHANGED <<working, independent, cancelled, delivery, queued, sameParent, claims>>

StartCorrection ==
    /\ ~busy /\ queued /\ busy' = TRUE /\ queued' = FALSE
    /\ UNCHANGED <<working, independent, cancelled, delivery, sameParent, claims>>

Move ==
    /\ sameParent /\ sameParent' = FALSE
    /\ UNCHANGED <<working, independent, cancelled, delivery, busy, queued, claims>>

Hold ==
    /\ delivery = "ready" /\ ~sameParent /\ delivery' = "held"
    /\ UNCHANGED <<working, independent, cancelled, busy, queued, sameParent, claims>>

Claim ==
    /\ delivery = "ready" /\ sameParent /\ ~busy /\ ~queued
    /\ delivery' = "delivered" /\ claims' = claims + 1 /\ busy' = TRUE
    /\ UNCHANGED <<working, independent, cancelled, queued, sameParent>>

Stop ==
    /\ cancelled' = cancelled \cup (working \ independent)
    /\ delivery' = IF delivery \in {"collecting", "ready", "held"} THEN "suppressed" ELSE delivery
    /\ UNCHANGED <<working, independent, busy, queued, sameParent, claims>>

Restart ==
    /\ working' = {} /\ busy' = FALSE
    /\ delivery' = IF delivery \in {"collecting", "ready"} THEN "held" ELSE delivery
    /\ UNCHANGED <<independent, cancelled, queued, sameParent, claims>>

Next ==
    \/ \E c \in Children : Finish(c) \/ Promote(c)
    \/ ParentFinishes \/ StartCorrection \/ Move \/ Hold \/ Claim \/ Stop \/ Restart

Spec == Init /\ [][Next]_vars
OneReturn == claims \in 0..1 /\ (delivery = "delivered" <=> claims = 1)
NoEarlyReturn == delivery \in {"ready", "delivered"} => working = {}
ClaimWasDue == [][claims' > claims =>
    delivery = "ready" /\ working = {} /\ ~busy /\ ~queued /\ sameParent]_vars
StopIsFinal == [][delivery = "suppressed" => delivery' = "suppressed"]_vars
StopRespectsOwnership == [][(cancelled' \ cancelled) \cap independent = {}]_vars
PromotionKeepsAssignments == [][independent' # independent => working' = working]_vars
HeldStaysQuiet == [][delivery = "held" => delivery' \in {"held", "suppressed"}]_vars
========================================================================
