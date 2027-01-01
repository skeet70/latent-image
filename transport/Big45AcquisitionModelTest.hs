module Main where

import Control.Monad (foldM, unless)
import qualified Data.Sequence as Seq
import qualified Data.Set as Set

data Epoch = A | B | APrime | ControllerGone deriving (Eq, Ord, Show)
data Peer = First | Second deriving (Eq, Ord, Show)
data Attempt = Idle | Waiting | Won | Denied | Finished deriving (Eq, Ord, Show)
data Ticket = Fresh | Spent Peer | Expired deriving (Eq, Ord, Show)
data Stage = BeforeIssue | Offered | NeedReference | NeedHold | NeedInstall | Installed | Reading | Draining | Closed deriving (Eq, Ord, Show)
data Work = Queued | Effected | Canceled | Completed deriving (Eq, Ord, Show)
data Outcome = Drained | Blocked deriving (Eq, Ord, Show)
data Policy = Proposed | DevnumOpen | LateInstall | LateDeliver | LateSubmit | ReusedQueue | DropOnCancel | EarlyRetire | ReplayReissue deriving (Eq, Show)
data Origin = Acquisition | Reader deriving (Eq, Show)
data Event
  = Issue | Start Peer | Consume Peer | Deny Peer | Replay Peer | Pin | HoldActive | Install | Deliver
  | Submit Int | Cancel Int | CompleteWork Int | RetireCallback Int | Fail Stage | Stop
  | Replace | Reset | LoseController | LosePath | Suspend | Refuse | BeginClose Outcome | Release | Handoff
  | LookupDevnum Epoch | Traffic Origin Epoch
  deriving (Eq, Show)
data Failure = AcquisitionTraffic | WrongTarget | LatePublication | LateDelivery | RevokedSubmission
  | DoubleConsume | EarlyRelease | InvalidHandoff | DroppedObligation | ReissuedTicket
  | InvalidTransition deriving (Eq, Show)

data State = State
  { current :: Epoch
  , member :: Bool
  , activePath :: Bool
  , suspended :: Bool
  , stopped :: Bool
  , revoked :: Bool
  , stage :: Stage
  , ticket :: Ticket
  , attempts :: (Attempt, Attempt)
  , owner :: Maybe Peer
  , replayDenied :: Bool
  , pinned :: Maybe Epoch
  , pmHeld :: Bool
  , lease :: Maybe Epoch
  , everInstalled :: Bool
  , accepted :: Int
  , retired :: Int
  , inFlight :: Maybe (Int, Work)
  , outcome :: Maybe Outcome
  , failedAt :: Maybe Stage
  , handedOff :: Bool
  , lookedUp :: Maybe Epoch
  } deriving (Eq, Ord, Show)

initial :: State
initial = State A True True False False False BeforeIssue Fresh (Idle, Idle) Nothing False Nothing False Nothing False 0 0 Nothing Nothing Nothing False Nothing

attempt :: Peer -> State -> Attempt
attempt First = fst . attempts
attempt Second = snd . attempts

putAttempt :: Peer -> Attempt -> State -> State
putAttempt First value s = s {attempts = (value, snd (attempts s))}
putAttempt Second value s = s {attempts = (fst (attempts s), value)}

live :: State -> Bool
live s = current s == A && member s && activePath s && not (suspended s || stopped s || revoked s)

eligible :: State -> Bool
eligible s = current s == A && member s && activePath s
  && suspended s == False && stopped s == False && revoked s == False

holding :: State -> Bool
holding s = pinned s == Just A && pmHeld s && lease s == Just A

activeStages :: [Stage]
activeStages = [NeedReference, NeedHold, NeedInstall, Installed, Reading]

-- Same-object PM, reset/topology invalidation, controller drain and exact-once completion are external premises.
steps :: Policy -> State -> [(Event, State)]
steps policy s
  | handedOff s = []
  | otherwise =
  [ (Issue, s {stage = Offered}) | stage s == BeforeIssue, live s ]
  ++ [ (Start peer, putAttempt peer Waiting s)
     | stage s == Offered, live s, peer <- [First, Second], attempt peer s == Idle ]
  ++ [ (Consume peer, (putAttempt peer Won s) {ticket = Spent peer, owner = Just peer, stage = NeedReference})
     | stage s == Offered, ticket s == Fresh, live s, peer <- [First, Second], attempt peer s == Waiting ]
  ++ [ (Deny peer, putAttempt peer Denied s)
     | Spent winner <- [ticket s], peer <- [First, Second], peer /= winner, attempt peer s == Waiting ]
  ++ [ (Replay peer, if policy == ReplayReissue
                       then s {replayDenied = True, ticket = Fresh, owner = Nothing, stage = Offered}
                       else s {replayDenied = True})
     | Spent peer <- [ticket s], not (replayDenied s) ]
  ++ [ (Pin, s {stage = NeedHold, pinned = Just A})
     | stage s == NeedReference, live s ]
  ++ [ (HoldActive, s {stage = NeedInstall, pmHeld = True})
     | stage s == NeedHold, live s, pinned s == Just A ]
  ++ [ (Install, s {stage = Installed, lease = Just A, everInstalled = True})
     | stage s == NeedInstall, policy == LateInstall || live s ]
  ++ [ (Deliver, s {stage = Reading})
     | stage s == Installed, policy == LateDeliver || live s ]
  ++ [ (Submit (accepted s + 1), s {accepted = accepted s + 1, inFlight = Just (accepted s + 1, Queued)})
     | stage s == Reading, accepted s < 2, inFlight s == Nothing, holding s
     , policy == LateSubmit || live s ]
  ++ [ (Traffic Reader target, s {inFlight = Just (request, Effected)})
     | Just (request, Queued) <- [inFlight s]
     , let target = if policy == ReusedQueue then current s else A ]
  ++ [ (Cancel request, s {inFlight = if policy == DropOnCancel then Nothing else Just (request, Canceled)})
     | revoked s, Just (request, work) <- [inFlight s], work `elem` [Queued, Effected] ]
  ++ [ (CompleteWork request, s {inFlight = Just (request, Completed)})
     | Just (request, work) <- [inFlight s], work `elem` [Queued, Effected, Canceled] ]
  ++ [ (RetireCallback request, s {inFlight = Nothing, retired = retired s + 1})
     | Just (request, work) <- [inFlight s]
     , work == Completed || (policy == EarlyRetire && work == Queued) ]
  ++ [ (Replace, s {current = B, member = False, activePath = False, revoked = True})
     | current s == A ]
  ++ [ (Reset, s {current = APrime, revoked = True})
     | current s == A ]
  ++ [ (LoseController, s {current = ControllerGone, member = False, activePath = False, revoked = True})
     | current s == A ]
  ++ [ (LosePath, s {activePath = False, revoked = True})
     | activePath s ]
  ++ [ (Suspend, s {suspended = True, activePath = False, revoked = True})
     | not (suspended s) ]
  ++ [ (Stop, s {stopped = True, revoked = True})
     | not (stopped s) ]
  ++ [ (Refuse, s {stage = Closed, ticket = Expired, outcome = Just Blocked
                  , attempts = (deny (attempt First s), deny (attempt Second s))})
     | stage s `elem` [BeforeIssue, Offered], not (live s), owner s == Nothing
     , let deny Waiting = Denied
           deny other = other ]
  ++ [ (Fail (stage s), s {stage = Draining, revoked = True, outcome = Just Blocked, failedAt = Just (stage s)})
     | stage s `elem` activeStages ]
  ++ [ (BeginClose Blocked, s {stage = Draining, revoked = True, outcome = Just Blocked})
     | stage s `elem` activeStages, revoked s ]
  ++ [ (BeginClose Drained, s {stage = Draining, revoked = True, outcome = Just Drained})
     | stage s == Reading, live s, accepted s == 2, retired s == 2, inFlight s == Nothing ]
  ++ [ (Release, (maybe id (\peer -> putAttempt peer Finished) (owner s)) s
       {stage = Closed, pinned = Nothing, pmHeld = False, lease = Nothing})
     | stage s == Draining, inFlight s == Nothing, accepted s == retired s
     , all (/= Waiting) [attempt First s, attempt Second s] ]
  ++ [ (Handoff, s {handedOff = True})
     | stage s == Closed, outcome s /= Nothing, not (handedOff s)
     , inFlight s == Nothing, all (/= Waiting) [attempt First s, attempt Second s] ]
  ++ [ (LookupDevnum (current s), s {lookedUp = Just (current s)})
     | policy == DevnumOpen, stage s == Offered, current s /= A, lookedUp s == Nothing ]
  ++ [ (Traffic Acquisition target, s {lookedUp = Nothing})
     | policy == DevnumOpen, Just target <- [lookedUp s] ]

oracle :: State -> Event -> State -> Maybe Failure
oracle before event after = case event of
  _ | ticketChanged -> Just ReissuedTicket
  Traffic Acquisition _ -> Just AcquisitionTraffic
  Traffic Reader target | target /= A -> Just WrongTarget
  Traffic Reader _ | invalidWork -> Just InvalidTransition
  Consume peer | ticket before /= Fresh || attempt peer before /= Waiting || not (eligible before)
    || owner after /= Just peer || ticket after /= Spent peer -> Just DoubleConsume
  Pin | stage before /= NeedReference || not (eligible before) || pinned after /= Just A -> Just InvalidTransition
  HoldActive | stage before /= NeedHold || not (eligible before) || pinned before /= Just A || not (pmHeld after) -> Just InvalidTransition
  Install | stage before /= NeedInstall || not (eligible before) || pinned before /= Just A
    || not (pmHeld before) || owner before == Nothing || lease after /= Just A
    || everInstalled before -> Just LatePublication
  Deliver | stage before /= Installed || not (eligible before) || lease before /= Just A -> Just LateDelivery
  Submit request | stage before /= Reading || not (eligible before) || not (holding before)
    || request /= accepted before + 1 || accepted before >= 2 || inFlight before /= Nothing
    || inFlight after /= Just (request, Queued) || accepted after /= request -> Just RevokedSubmission
  Cancel request | inFlight before `notElem` [Just (request, Queued), Just (request, Effected)]
    || inFlight after /= Just (request, Canceled) || retired after /= retired before -> Just DroppedObligation
  CompleteWork request | inFlight before `notElem` [Just (request, Queued), Just (request, Effected), Just (request, Canceled)]
    || inFlight after /= Just (request, Completed) || retired after /= retired before -> Just DroppedObligation
  RetireCallback request | inFlight before /= Just (request, Completed)
    || inFlight after /= Nothing || retired after /= retired before + 1 -> Just DroppedObligation
  Replay peer | ticket before /= Spent peer || after /= before {replayDenied = True} -> Just ReissuedTicket
  Deny peer | after /= putAttempt peer Denied before -> Just DoubleConsume
  BeginClose Drained | stage before /= Reading || not (eligible before)
    || accepted before /= 2 || retired before /= 2 || inFlight before /= Nothing
    || outcome after /= Just Drained -> Just InvalidTransition
  BeginClose Blocked | stage before `notElem` activeStages || not (revoked before)
    || outcome after /= Just Blocked -> Just InvalidTransition
  Release | stage before /= Draining || inFlight before /= Nothing
    || accepted before /= retired before || pinned after /= Nothing
    || pmHeld after || lease after /= Nothing -> Just EarlyRelease
  Handoff | stage before /= Closed || outcome before == Nothing || pinned before /= Nothing
    || pmHeld before || lease before /= Nothing || inFlight before /= Nothing
    || accepted before /= retired before
    || any (== Waiting) [attempt First before, attempt Second before] -> Just InvalidHandoff
  _ | not (stateInvariant after) -> Just InvalidTransition
  _ -> Nothing
  where
    ticketChanged = case ticket before of
      Spent peer -> ticket after /= Spent peer || owner after /= Just peer
      Expired -> ticket after /= Expired
      Fresh -> False
    invalidWork = case inFlight before of
      Just (request, Queued) -> inFlight after /= Just (request, Effected)
      _ -> True

stateInvariant :: State -> Bool
stateInvariant s =
  (not (pmHeld s) || pinned s == Just A)
  && (lease s == Nothing || (pmHeld s && pinned s == Just A && owner s /= Nothing))
  && (inFlight s == Nothing || (lease s == Just A && pmHeld s && pinned s == Just A))
  && (accepted s >= 0 && accepted s <= 2 && retired s >= 0 && retired s <= accepted s)
  && (inFlight s /= Nothing || accepted s == retired s)
  && (not (handedOff s) || (stage s == Closed && pinned s == Nothing && not (pmHeld s)
    && lease s == Nothing && inFlight s == Nothing))
  && (stage s /= Closed || all (/= Waiting) [attempt First s, attempt Second s])
  && case ticket s of
       Fresh -> owner s == Nothing
       Spent peer -> owner s == Just peer && attempt peer s `elem` [Won, Finished]
       Expired -> owner s == Nothing

data Result = Passed (Set.Set State) Int | Violated Failure [Event]

explore :: Policy -> Result
explore policy = go (Set.singleton initial) (Seq.singleton (initial, [])) 0
  where
    go seen queue edges = case Seq.viewl queue of
      Seq.EmptyL -> Passed seen edges
      (before, path) Seq.:< rest ->
        let next = steps policy before
            check [] = Nothing
            check ((event, after):remaining) = case oracle before event after of
              Just failure -> Just (failure, reverse (event : path))
              Nothing -> check remaining
        in case check next of
          Just (failure, witness) -> Violated failure witness
          Nothing ->
            let add (seenHere, queueHere) (event, after) =
                  if Set.member after seenHere
                    then (seenHere, queueHere)
                    else (Set.insert after seenHere, queueHere Seq.|> (after, event : path))
                (visited, pending) = foldl' add (seen, rest) next
            in go visited pending (edges + length next)

assert :: Bool -> String -> IO ()
assert valid message = unless valid (fail message)

blockedHandoff :: State -> Bool
blockedHandoff s = handedOff s && outcome s == Just Blocked && pinned s == Nothing
  && not (pmHeld s) && lease s == Nothing && inFlight s == Nothing && accepted s == retired s

follow :: [Event] -> IO State
follow = foldM advance initial
  where
    advance before event = case lookup event (steps Proposed before) of
      Nothing -> fail ("missing expected transition " ++ show event ++ " after " ++ show before)
      Just after -> case oracle before event after of
        Just failure -> fail ("invalid ordered transition " ++ show event ++ ": " ++ show failure)
        Nothing -> pure after

readAndRetire :: Int -> [Event]
readAndRetire request = [Submit request, Traffic Reader A, CompleteWork request, RetireCallback request]

start :: Peer -> [Event]
start peer = [Issue, Start peer, Consume peer]

testOrderedWitnesses :: IO ()
testOrderedWitnesses = do
  let withTwo peer loser = [Issue, Start First, Start Second, Consume peer, Deny loser]
      loaded = start First ++ [Pin, HoldActive]
      complete peer loser = withTwo peer loser ++ [Pin, HoldActive, Install, Deliver]
        ++ readAndRetire 1 ++ readAndRetire 2 ++ [BeginClose Drained, Release, Handoff]
      failurePrefix stageToFail = case stageToFail of
        NeedReference -> start First
        NeedHold -> start First ++ [Pin]
        NeedInstall -> loaded
        Installed -> loaded ++ [Install]
        Reading -> loaded ++ [Install, Deliver]
        _ -> []
      failurePath stageToFail = failurePrefix stageToFail
        ++ [Fail stageToFail, Release, Handoff]
      blocking prefix = prefix ++ [BeginClose Blocked, Release, Handoff]
  mapM_ (\(peer, loser) -> do
    state <- follow (complete peer loser)
    assert (handedOff state && owner state == Just peer && outcome state == Just Drained
      && accepted state == 2 && retired state == 2 && attempt loser state == Denied)
      "two-contender drain did not return only the admitted owner's resources")
    [(First, Second), (Second, First)]
  mapM_ (\(path, label) -> do
    state <- follow path
    assert (blockedHandoff state) (label ++ " did not return a blocked and drained attempt"))
    [ ([Suspend, Refuse, Handoff], "suspend before ticket")
    , ([Issue, Suspend, Refuse, Handoff], "suspend after ticket")
    , ([Issue, Stop, Refuse, Handoff], "stop with unconsumed ticket")
    , (blocking (loaded ++ [Stop]), "stop after active hold")
    , (blocking (loaded ++ [Suspend]), "PM suspension after active hold")
    , (blocking (loaded ++ [LosePath]), "topology loss after active hold")
    , (blocking (loaded ++ [Reset]), "reset after active hold")
    , (blocking (loaded ++ [Install, Reset]), "same-object reset between install and delivery")
    , ([Issue, Start First, Start Second, Consume First, Fail NeedReference, Deny Second
      , Replay First, Release, Handoff], "winner failure and losing contender refusal")
    , (start First ++ [Pin, HoldActive, Install, Deliver, Submit 1, Replace, Cancel 1
      , CompleteWork 1, RetireCallback 1, BeginClose Blocked, Release, Handoff]
      , "cancel followed by late completion and callback retirement")
    ]
  mapM_ (\stageToFail -> do
    state <- follow (failurePath stageToFail)
    assert (blockedHandoff state && failedAt state == Just stageToFail)
      ("failure did not retire at " ++ show stageToFail)) activeStages

expectFault :: Policy -> [Event] -> Failure -> IO ()
expectFault policy events expected = do
  let advance before event = case lookup event (steps policy before) of
        Nothing -> fail ("control lacks event " ++ show event)
        Just after -> case oracle before event after of
          Just failure | event == last events && failure == expected -> pure after
          Just failure -> fail ("control violated at wrong event: " ++ show failure)
          Nothing | event == last events -> fail ("control evaded oracle: " ++ show event)
          Nothing -> pure after
  _ <- foldM advance initial events
  pure ()

testIndividualCuts :: IO ()
testIndividualCuts = do
  let held = start First ++ [Pin, HoldActive]
      reader = held ++ [Install, Deliver]
  mapM_ (\cut -> do
    expectFault LateInstall (held ++ [cut, Install]) LatePublication
    expectFault LateDeliver (held ++ [Install, cut, Deliver]) LateDelivery
    expectFault LateSubmit (reader ++ [cut, Submit 1]) RevokedSubmission)
    [Stop, Suspend, LosePath, Reset]

main :: IO ()
main = do
  case explore Proposed of
    Violated failure path -> fail ("T1-A oracle: " ++ show failure ++ " after " ++ show path)
    Passed visited edges -> do
      testOrderedWitnesses
      testIndividualCuts
      assert (all stateInvariant (Set.toList visited)) "reached state broke acquisition invariants"
      putStrLn ("T1-A conditional histories: states=" ++ show (Set.size visited) ++ " edges=" ++ show edges)
  let controls =
        [ (DevnumOpen, AcquisitionTraffic)
        , (LateInstall, LatePublication)
        , (LateDeliver, LateDelivery)
        , (LateSubmit, RevokedSubmission)
        , (ReusedQueue, WrongTarget)
        , (DropOnCancel, DroppedObligation)
        , (EarlyRetire, DroppedObligation)
        , (ReplayReissue, ReissuedTicket)
        ]
  mapM_ (\(policy, expected) -> case explore policy of
    Violated failure path -> do
      assert (failure == expected) (show policy ++ " returned " ++ show failure ++ ", expected " ++ show expected)
      putStrLn (show policy ++ " shortest violation: " ++ show path)
    Passed _ _ -> fail (show policy ++ " evaded the shared safety oracle")) controls
