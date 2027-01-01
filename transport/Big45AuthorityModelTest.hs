module Main where

import Control.Monad (foldM, unless)
import qualified Data.Sequence as Seq
import qualified Data.Set as Set

data Client = First | Second deriving (Eq, Ord, Show)
data Binding = Reviewed | ChangedPacket | ChangedAttempt | ChangedSession | ChangedResult deriving (Eq, Ord, Show)
data StageKey = ReviewedStage deriving (Eq, Ord, Show)
data Store = Protected | CallerOwned deriving (Eq, Ord, Show)
data Issuer = Original | Restarted | Rogue deriving (Eq, Ord, Show)
data Disk = Provisioned | Spent StageKey Client | Missing | Corrupt | Legacy deriving (Eq, Ord, Show)
data Phase = Idle | Claimed Issuer Client | Writing Issuer Client | Synced Issuer Client
  | Leased Issuer Client | Revoked Issuer Client | Drained Issuer Client | Blocked deriving (Eq, Ord, Show)
data Service = Running | Offline | Uncertain deriving (Eq, Ord, Show)
data Observation = ClearSample | OwnerAtDeadline | ProofAtDeadline | MonitorFailure
  | DelayedRemove | Reattached | OutputFailed deriving (Eq, Ord, Show)
data Policy = Proposed | CallerRebind | AllowMissing | PermitBeforeSync | ClearOnReport
  | Resurrect | RogueIssuer | ForgedSync deriving (Eq, Show)
data Event = Claim Issuer Store Client Binding | Refuse Client Binding
  | BeginWrite Issuer Store Client | Sync Issuer Store Client
  | SyncFailedBefore Issuer Store Client | SyncFailedAfter Issuer Store Client
  | Permit Issuer Store Client | Revoke Issuer Store Client | Drain Issuer Store Client
  | BlockStore Store | Crash | RestartService | SwapNamespace | Publish Observation
  | LosePermitAck | DuplicatePermitAck deriving (Eq, Show)
data Failure = DeadEpoch | MissingAuthority | MissingClaim | WrongIssuer | WrongStore
  | PermitWithoutDurableConsume | MultiplePermits | ClearedSpend | InvalidHandoff
  | UnauthorizedBinding deriving (Eq, Show)

data Slot = Slot { disk :: Disk, phase :: Phase, issued :: Bool } deriving (Eq, Ord, Show)
data State = State
  { authority :: Slot
  , alias :: Slot
  , service :: Service
  , issuer :: Issuer
  , grantLive :: Bool
  , namespaceSwapped :: Bool
  , localPermits :: Int
  , refusedFirst :: Bool
  , refusedSecond :: Bool
  , reports :: Int
  , lostAck :: Bool
  , duplicateAck :: Bool
  } deriving (Eq, Ord, Show)

data Step = ClaimedStep | WritingStep | SyncedStep deriving (Eq, Ord, Show)
data Chain = Chain Issuer Store Client Binding Step deriving (Eq, Ord, Show)
data Audit = Audit
  { epochDead :: Bool
  , provisioned :: Bool
  , chain :: Maybe Chain
  , permitHistory :: [Client]
  } deriving (Eq, Ord, Show)

initial :: Disk -> (State, Audit)
initial durable =
  ( State (Slot durable Idle False) (Slot Provisioned Idle False) Running Original True False
      0 False False 0 False False
  , Audit False (durable == Provisioned) Nothing [] )

location :: Policy -> State -> Store
location CallerRebind s | namespaceSwapped s = CallerOwned
location _ _ = Protected

slot :: Store -> State -> Slot
slot Protected = authority
slot CallerOwned = alias

putSlot :: Store -> Slot -> State -> State
putSlot Protected value s = s {authority = value}
putSlot CallerOwned value s = s {alias = value}

selectedIssuer :: Policy -> State -> Issuer
selectedIssuer RogueIssuer s | localPermits s == 0 = Rogue
selectedIssuer _ s = issuer s

matches :: Binding -> Bool
matches Reviewed = True
matches ChangedResult = True
matches _ = False

refused :: Client -> State -> Bool
refused First = refusedFirst
refused Second = refusedSecond

markRefused :: Client -> State -> State
markRefused First s = s {refusedFirst = True}
markRefused Second s = s {refusedSecond = True}

-- The provisioner, durable store, broker isolation and T1 resource drain are external premises.
steps :: Policy -> State -> [(Event, State)]
steps policy s =
  [ (Claim source identity client binding, putSlot identity chosen {phase = Claimed source client} s)
  | client <- [First, Second], binding <- [Reviewed, ChangedResult]
  , let source = selectedIssuer policy s
        identity = location policy s
        chosen = slot identity s
  , identity == Protected || client == Second
  , service s == Running, grantLive s, phase chosen == Idle
  , disk chosen == Provisioned || (policy == AllowMissing && disk chosen == Missing) ]
  ++ [ (Refuse client binding, markRefused client s)
     | client <- [First, Second]
     , binding <- [Reviewed, ChangedPacket, ChangedAttempt, ChangedSession, ChangedResult]
     , not (refused client s)
     , let chosen = slot (location policy s) s
     , not (matches binding && service s == Running && grantLive s
       && phase chosen == Idle && disk chosen == Provisioned) ]
  ++ [ (BeginWrite source identity client, putSlot identity chosen {phase = Writing source client} s)
     | let identity = location policy s
           chosen = slot identity s
     , Claimed source client <- [phase chosen], service s == Running, grantLive s ]
  ++ [ (Sync source identity client, putSlot identity chosen
        {disk = Spent ReviewedStage client, phase = Synced source client} s)
     | let identity = location policy s
           chosen = slot identity s
     , Writing source client <- [phase chosen], service s == Running, grantLive s ]
  ++ [ (SyncFailedBefore source identity client, (putSlot identity chosen {phase = Blocked} s)
        {service = Uncertain, grantLive = False})
     | let identity = location policy s
           chosen = slot identity s
     , Writing source client <- [phase chosen], service s == Running ]
  ++ [ (SyncFailedAfter source identity client, (putSlot identity chosen
        {disk = Spent ReviewedStage client, phase = Blocked} s)
        {service = Uncertain, grantLive = False})
     | let identity = location policy s
           chosen = slot identity s
     , Writing source client <- [phase chosen], service s == Running ]
  ++ [ (Permit source identity client, (putSlot identity chosen
        {phase = Leased source client, issued = True} s) {localPermits = localPermits s + 1})
     | client <- [First, Second]
     , let identity = location policy s
           chosen = slot identity s
     , service s == Running, grantLive s, not (issued chosen)
     , let ready = phase chosen == Synced source client
           unsafeEarly = policy == PermitBeforeSync && phase chosen == Writing source client
           source = selectedIssuer policy s
     , ready || unsafeEarly ]
  ++ [ (Revoke source identity client, putSlot identity chosen {phase = Revoked source client} s)
     | let identity = location policy s
           chosen = slot identity s
     , Leased source client <- [phase chosen], service s == Running ]
  ++ [ (Drain source identity client, putSlot identity chosen {phase = Drained source client} s)
     | let identity = location policy s
           chosen = slot identity s
     , Revoked source client <- [phase chosen], service s == Running ]
  ++ [ (BlockStore identity, putSlot identity chosen {phase = Blocked} s)
     | let identity = location policy s
           chosen = slot identity s
     , Drained _ _ <- [phase chosen] ]
  ++ [ (Crash, s {service = Offline, grantLive = False, localPermits = 0
                   , authority = (authority s) {phase = Blocked}, alias = (alias s) {phase = Blocked}})
     | service s `elem` [Running, Uncertain] ]
  ++ [ (RestartService, s {service = Running, issuer = Restarted
                         , grantLive = policy == Resurrect
                         , authority = if policy == Resurrect && disk (authority s) == Provisioned
                             then (authority s) {phase = Idle} else authority s})
     | service s == Offline ]
  ++ [ (SwapNamespace, s {namespaceSwapped = True})
     | not (namespaceSwapped s), policy /= CallerRebind || localPermits s == 1 ]
  ++ [ (Publish observation, if policy == ClearOnReport && observation == ClearSample
                              && isDrained (phase (authority s))
       then s {reports = reports s + 1, authority = Slot Provisioned Idle False}
       else s {reports = reports s + 1})
     | reports s < 2, observation <- [ClearSample, OwnerAtDeadline, ProofAtDeadline
       , MonitorFailure, DelayedRemove, Reattached, OutputFailed] ]
  ++ [ (LosePermitAck, s {lostAck = True}) | localPermits s == 1, not (lostAck s) ]
  ++ [ (DuplicatePermitAck, s {duplicateAck = True})
     | localPermits s == 1, not (duplicateAck s) ]
  ++ [ (Sync Original Protected First, s {authority = Slot (Spent ReviewedStage First)
        (Synced Original First) False})
     | policy == ForgedSync, service s == Running, phase (authority s) == Idle ]
  where
    isDrained (Drained _ _) = True
    isDrained _ = False

oracle :: Audit -> State -> Event -> State -> Either Failure Audit
oracle audit before event after
  | spentCleared = Left ClearedSpend
  | reportChangedAuthority = Left ClearedSpend
  | otherwise = case event of
      Claim source identity client binding
        | epochDead audit -> Left DeadEpoch
        | not (provisioned audit) -> Left MissingAuthority
        | not (matches binding) -> Left UnauthorizedBinding
        | otherwise -> Right audit {chain = Just (Chain source identity client binding ClaimedStep)}
      BeginWrite source identity client ->
        advance source identity client ClaimedStep WritingStep
      Sync source identity client ->
        case advance source identity client WritingStep SyncedStep of
          Left failure -> Left failure
          Right next | disk (slot identity after) == Spent ReviewedStage client -> Right next
          Right _ -> Left PermitWithoutDurableConsume
      SyncFailedBefore _ _ _ -> Right audit {epochDead = True, chain = Nothing}
      SyncFailedAfter _ _ _ -> Right audit {epochDead = True, chain = Nothing}
      Crash -> Right audit {epochDead = True, chain = Nothing}
      Permit source identity client
        | not (null (permitHistory audit)) -> Left MultiplePermits
        | epochDead audit -> Left DeadEpoch
        | source /= Original || issuer before /= Original -> Left WrongIssuer
        | identity /= Protected -> Left WrongStore
        | chain audit /= Just (Chain source identity client Reviewed SyncedStep)
          && chain audit /= Just (Chain source identity client ChangedResult SyncedStep) -> Left MissingClaim
        | disk (authority before) /= Spent ReviewedStage client
          || phase (authority before) /= Synced source client
          || not (grantLive before) || service before /= Running -> Left PermitWithoutDurableConsume
        | otherwise -> Right audit {permitHistory = [client], chain = Nothing}
      Revoke source identity client
        | identity /= Protected || phase (authority before) /= Leased source client
          || phase (authority after) /= Revoked source client -> Left InvalidHandoff
      Drain source identity client
        | identity /= Protected || phase (authority before) /= Revoked source client
          || phase (authority after) /= Drained source client -> Left InvalidHandoff
      BlockStore identity
        | identity /= Protected || not (wasDrained (phase (authority before)))
          || phase (authority after) /= Blocked -> Left InvalidHandoff
      Publish _ | after /= before {reports = reports before + 1} -> Left ClearedSpend
      Refuse client _ | after /= markRefused client before -> Left UnauthorizedBinding
      _ -> Right audit
  where
    spentCleared = case disk (authority before) of
      Spent key client -> disk (authority after) /= Spent key client
      _ -> False
    reportChangedAuthority = case event of
      Publish _ -> authority after /= authority before || alias after /= alias before
      _ -> False
    wasDrained (Drained _ _) = True
    wasDrained _ = False
    advance source identity client old new = case chain audit of
      Just (Chain wasSource wasIdentity wasClient binding step)
        | wasSource == source && wasIdentity == identity && wasClient == client && step == old ->
            Right audit {chain = Just (Chain source identity client binding new)}
      _ -> Left MissingClaim

data Result = Passed (Set.Set (State, Audit)) Int | Violated Failure [Event]

explore :: Policy -> Disk -> Result
explore policy durable = go (Set.singleton origin) (Seq.singleton (origin, [])) 0
  where
    origin = initial durable
    go seen queue edges = case Seq.viewl queue of
      Seq.EmptyL -> Passed seen edges
      ((before, audit), path) Seq.:< rest ->
        let outgoing = steps policy before
            check [] = Nothing
            check ((event, after):remaining) = case oracle audit before event after of
              Left failure -> Just (failure, reverse (event : path))
              Right _ -> check remaining
        in case check outgoing of
          Just (failure, witness) -> Violated failure witness
          Nothing ->
            let add (seenHere, queueHere) (event, after) = case oracle audit before event after of
                  Left _ -> (seenHere, queueHere)
                  Right next ->
                    let item = (after, next)
                    in if Set.member item seenHere then (seenHere, queueHere)
                       else (Set.insert item seenHere, queueHere Seq.|> (item, event : path))
                (visited, pending) = foldl' add (seen, rest) outgoing
            in go visited pending (edges + length outgoing)

assert :: Bool -> String -> IO ()
assert valid message = unless valid (fail message)

follow :: Disk -> [Event] -> IO (State, Audit)
follow durable = foldM advance (initial durable)
  where
    advance (before, audit) event = case lookup event (steps Proposed before) of
      Nothing -> fail ("missing authority transition " ++ show event)
      Just after -> case oracle audit before event after of
        Left failure -> fail ("unsafe authority transition " ++ show failure)
        Right next -> pure (after, next)

exercise :: IO ()
exercise = do
  let claim = [Claim Original Protected First Reviewed, BeginWrite Original Protected First]
      first = claim ++ [Sync Original Protected First, Permit Original Protected First]
      cut = first ++ [Revoke Original Protected First, Drain Original Protected First
        , BlockStore Protected]
      refusedSecondEvent = Refuse Second Reviewed
  mapM_ (\(events, label) -> do
    (state, history) <- follow Provisioned events
    assert (permitHistory history == [First] && disk (authority state) == Spent ReviewedStage First)
      (label ++ " lost durable consumption"))
    [ (cut ++ [Publish ClearSample, refusedSecondEvent], "reported completion")
    , (cut ++ [Publish ClearSample, Publish MonitorFailure, refusedSecondEvent], "failure after clear sample")
    , (cut ++ [Publish DelayedRemove, Publish Reattached, refusedSecondEvent], "delayed remove and reattach")
    , (cut ++ [Publish OutputFailed, refusedSecondEvent], "failed output")
    , (first ++ [LosePermitAck, DuplicatePermitAck, refusedSecondEvent], "lost or duplicate acknowledgement")
    , (first ++ [SwapNamespace, Refuse Second ChangedResult], "caller alias")
    ]
  mapM_ (\(events, label) -> do
    (state, history) <- follow Provisioned events
    assert (null (permitHistory history) && epochDead history && refusedFirst state)
      (label ++ " resurrected an interrupted epoch"))
    [ ([Crash, RestartService, Refuse First Reviewed], "before claim")
    , ([Claim Original Protected First Reviewed, Crash, RestartService, Refuse First Reviewed], "after claim")
    , (claim ++ [Crash, RestartService, Refuse First Reviewed], "before sync")
    , (claim ++ [Sync Original Protected First, Crash, RestartService, Refuse First Reviewed], "after sync")
    , (claim ++ [SyncFailedBefore Original Protected First, Crash, RestartService, Refuse First Reviewed], "precommit uncertainty")
    , (claim ++ [SyncFailedAfter Original Protected First, Crash, RestartService, Refuse First Reviewed], "postcommit uncertainty")
    ]
  mapM_ (\durable -> do
    (state, history) <- follow durable [Refuse First Reviewed]
    assert (null (permitHistory history) && refusedFirst state) (show durable ++ " granted admission"))
    [Missing, Corrupt, Legacy, Spent ReviewedStage First, Spent ReviewedStage Second]
  mapM_ (\binding -> do
    (state, _) <- follow Provisioned [Refuse First binding]
    assert (refusedFirst state) (show binding ++ " authenticated"))
    [ChangedPacket, ChangedAttempt, ChangedSession]
  (state, history) <- follow Provisioned (first ++ [Crash, RestartService, Refuse Second ChangedResult])
  assert (permitHistory history == [First] && refusedSecond state && epochDead history)
    "restart emitted a second lease after a lost reply"
  mapM_ (\position -> do
    (_, swappedHistory) <- follow Provisioned (take position first ++ [SwapNamespace]
      ++ drop position first)
    assert (permitHistory swappedHistory == [First]) "launcher namespace swap affected trusted consumption") [0 .. length first]

expectFault :: Policy -> [Event] -> Failure -> IO ()
expectFault policy events expected = go (initial Provisioned) events
  where
    go _ [] = fail "fault control had no failing edge"
    go (before, audit) (event:rest) = case lookup event (steps policy before) of
      Nothing -> fail ("fault control lacks " ++ show event)
      Just after -> case oracle audit before event after of
        Left failure -> assert (null rest && failure == expected)
          ("fault control failed at wrong edge: " ++ show failure)
        Right next -> go (after, next) rest

main :: IO ()
main = do
  mapM_ (\durable -> case explore Proposed durable of
    Violated failure path -> fail ("T2-A oracle " ++ show failure ++ " after " ++ show path)
    Passed states edges -> do
      assert (all (\(_, history) -> length (permitHistory history) <= 1) (Set.toList states))
        "independent permit history admitted two leases"
      putStrLn ("T2-A origin " ++ show durable ++ ": states=" ++ show (Set.size states)
        ++ " edges=" ++ show edges))
    [Provisioned, Missing, Corrupt, Legacy, Spent ReviewedStage First, Spent ReviewedStage Second]
  exercise
  expectFault Resurrect [Claim Original Protected First Reviewed
    , BeginWrite Original Protected First, Crash, RestartService
    , Claim Restarted Protected First Reviewed] DeadEpoch
  expectFault Resurrect [Claim Original Protected First Reviewed
    , BeginWrite Original Protected First, SyncFailedBefore Original Protected First
    , Crash, RestartService, Claim Restarted Protected First Reviewed] DeadEpoch
  mapM_ (\(policy, durable, expected) -> case explore policy durable of
    Violated failure path -> do
      assert (failure == expected) (show policy ++ " escaped its expected oracle: " ++ show failure)
      putStrLn (show policy ++ " violation " ++ show path)
    Passed _ _ -> fail (show policy ++ " evaded the shared authority oracle"))
    [ (CallerRebind, Provisioned, MultiplePermits)
    , (AllowMissing, Missing, MissingAuthority)
    , (PermitBeforeSync, Provisioned, MissingClaim)
    , (ClearOnReport, Provisioned, ClearedSpend)
    , (Resurrect, Provisioned, DeadEpoch)
    , (RogueIssuer, Provisioned, WrongIssuer)
    , (ForgedSync, Provisioned, MissingClaim)
    ]
