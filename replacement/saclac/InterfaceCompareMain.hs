{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (join, unless)
import Data.Aeson
import qualified Data.Aeson.Types as J
import qualified Data.ByteString.Lazy as L
import Data.Char (isHexDigit)
import Data.List (find)
import qualified Data.Text as Text
import Data.Word (Word8, Word16, Word32)
import qualified FujiAF.FirstStage as F
import qualified FujiAF.Host as H
import System.Environment (getArgs)
import Text.Read (readMaybe)
import qualified Emulation.Sha256 as SHA
import qualified Replacement.Saclac.Extents as Extents
import qualified Replacement.Saclac.Command17Provenance as Command17
import qualified Replacement.Saclac.PayloadProjection as Payload
import qualified Replacement.Saclac.RootCycles as RootCycles

newtype Address = Address Word32 deriving (Eq, Show)
instance FromJSON Address where
  parseJSON = withText "guest address" $ \text ->
    maybe (fail "invalid guest address") (pure . Address) (readMaybe (Text.unpack text))
instance ToJSON Address where toJSON (Address address) = toJSON address

data Argument = WordArgument Word32 | MemoryArgument (Maybe Address) [Word8] deriving (Eq, Show)
instance FromJSON Argument where
  parseJSON = withObject "reply argument" $ \value -> do
    kind <- value .: "kind" :: J.Parser String
    case kind of
      "word" -> WordArgument <$> value .: "value"
      "memory" -> MemoryArgument <$> value .:? "address" <*> value .: "bytes"
      _ -> fail "unknown reply argument"
instance ToJSON Argument where
  toJSON argument = case argument of
    WordArgument value -> object ["kind" .= ("word" :: String), "value" .= value]
    MemoryArgument address bytes -> object ["kind" .= ("memory" :: String), "address" .= address, "bytes" .= bytes]

data Event
  = QueueIn Word16 Word8 [Word8]
  | PeerRequest Word8 Word16 [Word8]
  | Callback Address
  | ClientReply Address Address [Argument]
  | ServiceRequest Address [Argument]
  | Store Address [Word8]
  -- | A stored byte from a Command17 word its sender does not define.
  | MaskedStore Address
  -- | A stored byte Root copied from a message word its sender does not write.
  | MaskedPadding Address
  deriving (Eq, Show)
instance FromJSON Event where
  parseJSON = withObject "interface event" $ \value -> do
    kind <- value .: "kind" :: J.Parser String
    case kind of
      "queue-in" -> QueueIn <$> value .: "operation" <*> value .: "sender" <*> value .: "payload"
      "peer-request" -> PeerRequest <$> value .: "queue" <*> value .: "operation" <*> value .: "payload"
      "callback" -> Callback <$> value .: "entry"
      "client-reply" -> ClientReply <$> value .: "entry" <*> value .: "target" <*> value .: "arguments"
      "service-request" -> ServiceRequest <$> value .: "entry" <*> value .: "arguments"
      "store" -> Store <$> value .: "address" <*> value .: "bytes"
      _ -> fail "unknown interface event"
instance ToJSON Event where
  toJSON event = case event of
    QueueIn operation sender payload -> object ["kind" .= ("queue-in" :: String), "operation" .= operation, "sender" .= sender, "payload" .= payload]
    PeerRequest queue operation payload -> object ["kind" .= ("peer-request" :: String), "queue" .= queue, "operation" .= operation, "payload" .= payload]
    Callback entry -> object ["kind" .= ("callback" :: String), "entry" .= entry]
    -- The client-visible call: stock observes it at its reply helpers' `blx` into the client and
    -- Root at its client call veneer; the helper site is retired saclac code, so it is not compared.
    ClientReply _ target arguments -> object ["kind" .= ("client-reply" :: String), "target" .= target, "arguments" .= arguments]
    ServiceRequest entry arguments -> object ["kind" .= ("service-request" :: String), "entry" .= entry, "arguments" .= arguments]
    Store address bytes -> object ["kind" .= ("store" :: String), "address" .= address, "bytes" .= bytes]
    MaskedStore address -> object ["kind" .= ("store" :: String), "address" .= address, "masked" .= ("command17-undefined-word" :: String)]
    MaskedPadding address -> object ["kind" .= ("store" :: String), "address" .= address, "masked" .= ("copied-sender-padding" :: String)]

data Observed = Observed { observedInstructions :: Integer, observedEvent :: Event }
instance FromJSON Observed where
  parseJSON = withObject "observed event" $ \value -> Observed <$> value .: "instructions" <*> value .: "event"

data ReachedMilestone = ReachedMilestone { reachedPhase :: String, reachedAt :: Maybe Integer }
instance FromJSON ReachedMilestone where
  parseJSON = withObject "milestone" $ \value -> ReachedMilestone <$> value .: "phase" <*> value .:? "reached"

newtype Digest = Digest Text.Text deriving (Eq, Show)
instance FromJSON Digest where
  parseJSON = withText "SHA-256" $ \text ->
    if Text.length text == 64 && Text.all isHexDigit text then pure (Digest text) else fail "invalid SHA-256"

newtype Binding = Binding Digest deriving (Eq, Show)
instance FromJSON Binding where
  parseJSON = withObject "input binding" $ \value -> Binding <$> value .: "sha256"

data Watch = Watch
  { watchStart :: Address
  , watchEnd :: Address
  , watchFetches :: Integer
  }
instance FromJSON Watch where
  parseJSON = withObject "watch" $ \value -> Watch <$> value .: "start" <*> value .: "end" <*> value .: "fetches"

data Receipt = Receipt
  { scenario :: String
  , events :: [Event]
  , timedEvents :: [Observed]
  , milestones :: [ReachedMilestone]
  , stockFetches :: Integer
  , watches :: [Watch]
  , observationStart :: Integer
  , checkpointAt :: Maybe Integer
  -- | The board tick of a board-clock schedule's `end` stimulus, when the run stopped exactly there.
  , scheduleEnd :: Maybe Integer
  -- | The instructions the side executed in all.
  , executedInstructions :: Integer
  , inputBindings :: [Binding]
  , observationError :: Maybe String
  , machineFailure :: Maybe String
  }
instance FromJSON Receipt where
  parseJSON = withObject "census receipt" $ \value -> do
    name <- value .: "scenario"
    rows <- (withObject "interface" (.: "events") =<< value .: "interface") :: J.Parser [Observed]
    phases <- value .: "milestones"
    ranges <- value .: "action_ranges" :: J.Parser [Value]
    fetches <- traverse (withObject "action range" (.: "fetches")) ranges
    watches <- value .: "watch" :: J.Parser [Watch]
    bindings <- value .: "inputs"
    start <- value .: "observation_start_instructions"
    checkpoint <- value .:? "checkpoint"
    checkpointTick <- traverse (withObject "checkpoint" $ \row ->
      withObject "checkpoint record" (.: "instructions") =<< row .: "record") checkpoint
    executed <- value .: "instructions"
    stimuli <- value .:? "stimuli"
    ending <- traverse (withObject "stimuli" $ \row -> do
      clock <- row .: "clock"
      points <- row .: "points" :: J.Parser [Value]
      final <- case reverse points of
        point : _ -> withObject "stimulus point" (\entry -> do
          action <- withObject "stimulus" (.: "action") =<< entry .: "stimulus"
          tick <- entry .: "tick"
          at <- entry .: "instructions"
          pure (if (action :: String) == "end" && at == (executed :: Integer) then Just tick else Nothing)) point
        [] -> pure Nothing
      pure (if (clock :: String) == "board-ticks" then final else Nothing)) stimuli
    Receipt name (concatMap (normalize . observedEvent) rows) rows phases (sum fetches)
      watches start checkpointTick (join ending) executed bindings <$> value .:? "error" <*> value .:? "machine_failure"

normalize :: Event -> [Event]
normalize (Store (Address address) bytes) = zipWith (\offset byte -> Store (Address (address + offset)) [byte]) [0..] bytes
normalize event = [event]

-- | Splits each store into its bytes and masks the ones Command17 provenance marks for this role.
maskCommand17 :: Command17.Role -> Receipt -> Receipt
maskCommand17 role receipt = receipt { events = concatMap (normalize . observedEvent) rows, timedEvents = rows }
  where
    split (Observed tick event) = map (Observed tick) (normalize event)
    expanded = concatMap split (timedEvents receipt)
    rows = zipWith mark (Command17.masked role (map (seen . observedEvent) expanded)) expanded
    mark True (Observed tick (Store address _)) = Observed tick (MaskedStore address)
    mark _ row = row
    seen (QueueIn operation _ payload) = Command17.Received operation payload
    seen (Store (Address address) [byte]) = Command17.Stored (toInteger address) byte
    seen _ = Command17.Unrelated

-- | Root's receive loop copies command 0x3b0d from sender 3 whole to its block at 0x0169d128 (X-M1 1.50
-- 0xf01c14..0xf01c28 through table 0xefbb54), including the word at +4 that the sender 0x00ef9264
-- never writes (payload-fields: padding 4..7 of incoming queue 3 operation 0x3b0d). A stored byte of
-- that word equal to the latest 0x3b0d's byte there is the sender's stack contents, copied: masked.
maskCopiedPadding :: Receipt -> Receipt
maskCopiedPadding receipt = receipt { events = map observedEvent rows, timedEvents = rows }
  where
    rows = go Nothing (timedEvents receipt)
    go _ [] = []
    go latest (row@(Observed tick event) : rest) = case event of
      QueueIn 0x3b0d 3 payload -> row : go (Just payload) rest
      Store (Address address) [byte]
        | Just payload <- latest, address >= 0x0169d12c, address < 0x0169d130
        , drop (fromIntegral (address - 0x0169d128)) payload `startsWith` byte ->
            Observed tick (MaskedPadding (Address address)) : go latest rest
      _ -> row : go latest rest
    startsWith (first : _) byte = first == byte
    startsWith [] _ = False

load :: FilePath -> IO Receipt
load path = do
  bytes <- H.readRegular (16 * 1024 * 1024) path
  either H.failH pure (eitherDecodeStrict bytes)

applyProjection :: Payload.Role -> Payload.Declaration -> Receipt -> IO Receipt
applyProjection role declaration receipt = do
  rows <- traverse projectObserved (timedEvents receipt)
  pure receipt { events = concatMap (normalize . observedEvent) rows, timedEvents = rows }
  where
    projectObserved (Observed tick event) = Observed tick <$> case event of
      QueueIn operation sender bytes -> QueueIn operation sender <$> payloadFields Payload.Incoming sender operation bytes
      PeerRequest queue operation bytes -> PeerRequest queue operation <$> payloadFields Payload.Outgoing queue operation bytes
      _ -> pure event
    payloadFields direction queue operation = either H.failH pure . Payload.projectPayload role declaration direction (Payload.QueueId queue) (Payload.Operation operation)

-- | The owned role of one compared lane: its linked symbol table, bound to the candidate its census
-- observed through the staging receipt (candidate DAT and fixed body) and the stage contract
-- (fixed body and linked symbols). Any break in that chain refuses the comparison.
data ImageBinding = ImageBinding { bindingContract :: FilePath, bindingStaging :: FilePath, bindingSymbols :: FilePath }

imageBinding :: String -> IO ImageBinding
imageBinding text = case splitOn ',' text of
  [contract, staging, symbols] -> pure (ImageBinding contract staging symbols)
  _ -> H.failH "an image binding is CONTRACT,STAGING,SYMBOLS"
  where
    splitOn separator value = case break (== separator) value of
      (part, []) -> [part]
      (part, _ : rest) -> part : splitOn separator rest

ownedRole :: Receipt -> ImageBinding -> IO (Payload.Role, Value)
ownedRole receipt binding = do
  observed <- case inputBindings receipt of
    _ : Binding (Digest candidate) : _ -> pure candidate
    _ -> H.failH "census receipt has no candidate binding"
  contract <- jsonFile (bindingContract binding)
  staging <- jsonFile (bindingStaging binding)
  symbolsBytes <- H.readRegular (16 * 1024 * 1024) (bindingSymbols binding)
  let symbolsDigest = Text.pack (SHA.sha256Hex (SHA.sha256 symbolsBytes))
  let field path value = either H.failH pure (J.parseEither path value)
  stagedCandidate <- field (withObject "staging" (.: "dat_sha256")) staging
  stagedBody <- field (withObject "staging" (.: "body_sha256")) staging
  contractBody <- field (withObject "contract" (\row -> row .: "fixed_body" >>= withObject "fixed body" (.: "sha256"))) contract
  contractSymbols <- field (withObject "contract" (.: "linked_symbols_sha256")) contract
  H.ensure (stagedCandidate == observed) "staging receipt names another candidate than the census observed"
  H.ensure (stagedBody == (contractBody :: Text.Text)) "staging receipt and stage contract name different fixed bodies"
  H.ensure (contractSymbols == symbolsDigest) "symbol table is not the stage contract's linked symbols"
  symbols <- either H.failH pure (F.parseSymbols symbolsBytes)
  let resolve name = either Left (Right . F.symbolAddress) (F.lookupSymbol symbols (Text.unpack name))
  pure (Payload.OwnedRole resolve, object ["candidate_sha256" .= observed, "fixed_body_sha256" .= stagedBody, "linked_symbols_sha256" .= symbolsDigest])
  where jsonFile path = H.readRegular (1024 * 1024) path >>= either H.failH pure . eitherDecodeStrict

healthy :: Receipt -> Bool
healthy receipt = observationError receipt == Nothing && machineFailure receipt == Nothing
  && not (null (events receipt))

projectionInputs :: Receipt -> Maybe [Binding]
projectionInputs receipt = case inputBindings receipt of
  run : _firmware : rest -> Just (run : rest)
  _ -> Nothing

-- | How a census milestone closes each side. 'AtInstruction' drops every event after the instruction
-- at which the census first observed the milestone's menu state. That instruction is a poll of the
-- UI task, not a point in Root's input stream, so an input another stock task sends Root right
-- after the UI change lands on either side of it with the poll's phase. 'WholeRootCycles' pairs
-- every side in whole Root cycles from its own start: from its @from@-th cycle (0: from its first
-- event) through the cycles stock started by its milestone or, at @window-end@, completed by the
-- shared end. 'FromRootCycle' keeps every side from its own @from@-th cycle to the shared window
-- end, the last cycle included however far it ran; the caller admits it only when every side was
-- quiescent before its end.
data Close = AtInstruction | WholeRootCycles Int Int | FromRootCycle Int Integer

-- | The start of a Root cycle: the cyclic callback 0xf2f6ac (channel `cyclic-callback` of the payload
-- declaration), which posts the cycle's 0x3b4b (payload-fields `0x00f2f6ac posts 0x3b4b`) and is the
-- `first` of that pair.
cyclePost :: Observed -> Bool
cyclePost row = case observedEvent row of
  Callback (Address 0x00f2f6ac) -> True
  _ -> False

reachedTick :: String -> Receipt -> Maybe Integer
reachedTick phase receipt = reachedAt =<< find ((== phase) . reachedPhase) (milestones receipt)

-- | The Root cycles a side started by its milestone.
cyclesAt :: String -> Receipt -> Maybe Int
cyclesAt phase receipt = do
  tick <- reachedTick phase receipt
  pure (RootCycles.cyclesBy cyclePost observedInstructions tick (timedEvents receipt))

-- | The milestones that close each side at the end of its own stream rather than at a census phase.
ends :: [String]
ends = ["window-end", "idle-end"]

-- | A side's stream, closed by the milestone marker, and the marker's index. @window-end@ closes a
-- side after its last event when it is a route resumed at the saved post-boot checkpoint, or a
-- continuous board-clock route that stopped exactly at its schedule's `end` stimulus; the caller
-- requires every side's end at the same board tick. @idle-end@ closes a side after its last event
-- too, at the end of its own instruction-clocked idle; sides end at different times, so the caller
-- admits it only in whole Root cycles. A census milestone the side reached closes it at its
-- instruction. Each is then cut to whole Root cycles when 'Close' says so. A side that reaches
-- none carries no marker.
project :: Close -> Maybe String -> Receipt -> ([Value], Int)
project _ Nothing receipt = (map toJSON (events receipt), length (events receipt))
project close (Just phase) receipt
  | phase == "window-end", resumed || scheduled = keep (timedEvents receipt)
  | phase == "idle-end" = keep (timedEvents receipt)
  | Just tick <- reachedTick phase receipt = keep (case close of
      AtInstruction -> takeWhile ((<= tick) . observedInstructions) (timedEvents receipt)
      _ -> timedEvents receipt)
  | otherwise = (map toJSON (events receipt), length (events receipt))
  where
    marker = object ["milestone" .= phase]
    resumed = maybe False (\tick -> tick > 0 && tick == observationStart receipt) (checkpointAt receipt)
    scheduled = checkpointAt receipt == Nothing && scheduleEnd receipt /= Nothing
    keep rows =
      let left = concatMap (normalize . observedEvent) (cut rows)
       in (map toJSON left ++ [marker], length left)
    cut rows = case close of
      AtInstruction -> rows
      WholeRootCycles from cycles -> RootCycles.fromCycle cyclePost from (RootCycles.wholeCycles cyclePost cycles rows)
      FromRootCycle from _ -> RootCycles.fromCycle cyclePost from rows

spanValue :: Extents.Extent -> Value
spanValue extent = object ["start" .= Extents.extentLow extent, "end" .= Extents.extentHigh extent]

fetchReceipts :: [Extents.Extent] -> Receipt -> [Value]
fetchReceipts extents receipt =
  [ object ["start" .= low, "end" .= high, "fetches" .= watchFetches row]
  | row <- watches receipt
  , let Address low = watchStart row
        Address high = watchEnd row
  , any (\extent -> Extents.extentLow extent == low && Extents.extentHigh extent == high) extents
  ]

runValue :: Bool -> [Extents.Extent] -> Close -> Maybe String -> Receipt -> IO Value
runValue compatible extents close phase receipt = do
  digest <- case inputBindings receipt of
    _ : Binding (Digest image) : _ -> pure image
    _ -> H.failH "census receipt has no firmware binding"
  let (observations, _) = project close phase receipt
  pure (object
    [ "image_sha256" .= digest
    , "complete" .= (compatible && healthy receipt)
    , "fetch_receipts" .= fetchReceipts extents receipt
    , "events" .= observations
    ])

-- | The options after the five positional paths, each with its value.
options :: [String] -> IO [(String, String)]
options [] = pure []
options (key : value : rest)
  | key `elem` ["--milestone", "--close", "--from-root-cycle", "--quiescent", "--control", "--candidate-image", "--control-image"] = ((key, value) :) <$> options rest
  | otherwise = H.failH ("unknown option " ++ key)
options _ = H.failH "an option needs a value"

main :: IO ()
main = do
  arguments <- getArgs
  let usage = "usage: saclac-interface-compare STOCK_JSON CANDIDATE_JSON WRONG_JSON FIELDS_JSON OUTPUT_JSON --candidate-image CONTRACT,STAGING,SYMBOLS --control-image CONTRACT,STAGING,SYMBOLS [--milestone PHASE [--close instruction|whole-root-cycles|root-cycles-to-end [--from-root-cycle N] [--quiescent INSTRUCTIONS]]] [--control NAME]"
  (stockPath, candidatePath, controlPath, projectionPath, output) <- case take 5 arguments of
    [stock, candidate, control, fields, target] -> pure (stock, candidate, control, fields, target)
    _ -> H.failH usage
  given <- options (drop 5 arguments)
  let phase = lookup "--milestone" given
      variant = maybe "unconditional-command-present-store" id (lookup "--control" given)
      required key = maybe (H.failH usage) imageBinding (lookup key given)
  candidateBinding <- required "--candidate-image"
  controlBinding <- required "--control-image"
  declaration <- H.readRegular (1024 * 1024) projectionPath >>= either H.failH pure . Payload.parseDeclaration
  stockReceipt <- maskCopiedPadding . maskCommand17 Command17.StockRole <$> load stockPath
  candidateReceipt <- maskCopiedPadding . maskCommand17 Command17.OwnedRole <$> load candidatePath
  controlReceipt <- maskCopiedPadding . maskCommand17 Command17.OwnedRole <$> load controlPath
  (candidateRole, candidateBound) <- ownedRole candidateReceipt candidateBinding
  (controlRole, controlBound) <- ownedRole controlReceipt controlBinding
  stock <- applyProjection Payload.StockRole declaration stockReceipt
  candidate <- applyProjection candidateRole declaration candidateReceipt
  control <- applyProjection controlRole declaration controlReceipt
  -- A continuous window end is one bound only when every side stopped at the same scheduled tick.
  let sides = [stock, candidate, control]
      continuous = all ((== Nothing) . checkpointAt) sides
      sameEnd = case map scheduleEnd sides of
        first : rest -> first /= Nothing && all (== first) rest
        [] -> False
  unless (phase /= Just "window-end" || not continuous || sameEnd)
    (H.failH "window-end needs every continuous side to stop at the same scheduled end tick")
  let sameScenario = scenario stock == scenario candidate && scenario stock == scenario control
      sameInputs = case map projectionInputs [stock, candidate, control] of
        [Just left, Just middle, Just right] -> left == middle && left == right
        _ -> False
      compatible = sameScenario && sameInputs
  from <- case lookup "--from-root-cycle" given of
    Nothing -> pure 0
    Just text | Just first <- readMaybe text, first >= 0 -> pure first
    Just text -> H.failH ("invalid --from-root-cycle " ++ text)
  close <- case (lookup "--close" given, phase) of
    (close, Just "idle-end") | close /= Just "whole-root-cycles" -> H.failH "idle-end needs --close whole-root-cycles"
    (Nothing, _) | from == 0 -> pure AtInstruction
    (Just "instruction", _) | from == 0 -> pure AtInstruction
    (Just "whole-root-cycles", Just name) | name `notElem` ends, Just cycles <- cyclesAt name stock, from <= cycles ->
      pure (WholeRootCycles from cycles)
    -- At the end every side keeps the cycles stock completed; a side that completed fewer refuses.
    (Just "whole-root-cycles", Just name) | name `elem` ends -> case RootCycles.pairedAtEnd cyclePost (map timedEvents sides) of
      Right cycles | from <= cycles -> pure (WholeRootCycles from cycles)
      Right cycles -> H.failH ("whole-root-cycles at " ++ name ++ ": stock completed " ++ show cycles ++ " Root cycles, fewer than --from-root-cycle " ++ show from)
      Left (side, completed) -> H.failH ("whole-root-cycles at " ++ name ++ ": incomplete: the " ++ (if side == 1 then "candidate" else "control")
        ++ " completed " ++ show completed ++ " Root cycles by its end, stock " ++ show (RootCycles.completedCycles cyclePost (timedEvents stock)))
    (Just "whole-root-cycles", _) -> H.failH "whole-root-cycles needs window-end, idle-end or a census milestone stock reached after the start cycle"
    -- Every side from its own start cycle to the shared end, admitted only when no side's Root was
    -- still active within the margin before its end, so no side's transition is cut short.
    (Just "root-cycles-to-end", Just "window-end") -> do
      margin <- case lookup "--quiescent" given >>= readMaybe of
        Just (instructions :: Integer) | instructions > 0 -> pure instructions
        _ -> H.failH "root-cycles-to-end needs --quiescent INSTRUCTIONS"
      let named = zip ["stock", "candidate", "control"] sides
      case [name | (name, side) <- named, RootCycles.startedCycles cyclePost (timedEvents side) < from] of
        name : _ -> H.failH ("root-cycles-to-end: incomplete: the " ++ name ++ " started fewer than " ++ show from ++ " Root cycles")
        [] -> pure ()
      case [ (name, executedInstructions side) | (name, side) <- named
           , not (RootCycles.quietBefore observedInstructions margin (executedInstructions side) (timedEvents side)) ] of
        (name, end) : _ -> H.failH ("root-cycles-to-end: the " ++ name ++ " has a Root event within " ++ show margin
          ++ " instructions of its end at " ++ show end)
        [] -> pure (FromRootCycle from margin)
    (Just "root-cycles-to-end", _) -> H.failH "root-cycles-to-end needs window-end"
    (Just other, _) | other /= "instruction" -> H.failH ("unknown close " ++ other)
    _ -> H.failH "--from-root-cycle needs --close whole-root-cycles"
  let (_, mark) = project close phase stock
      closing = case close of
        AtInstruction -> []
        WholeRootCycles start cycles ->
          ["close" .= ("whole-root-cycles" :: String), "from_root_cycle" .= start, "root_cycles" .= cycles]
        FromRootCycle start margin ->
          ["close" .= ("root-cycles-to-end" :: String), "from_root_cycle" .= start, "quiescent_instructions" .= margin]
      milestone = fmap (\name -> object (["name" .= name, "observation" .= mark] ++ closing)) phase
  stockRun <- runValue compatible Extents.extents close phase stock
  ownedRun <- runValue compatible [Extents.fixedExtent] close phase candidate
  wrongRun <- runValue compatible [Extents.fixedExtent] close phase control
  L.writeFile output (encode (object
    [ "schema" .= (1 :: Int)
    , "mode" .= ("interface-stream" :: String)
    , "subsystem" .= ("saclac" :: String)
    , "scenario" .= scenario stock
    , "payload_projection" .= Payload.declarationJson declaration
    , "retired_extents" .= map spanValue Extents.extents
    , "owned_extents" .= [spanValue Extents.fixedExtent]
    , "stock" .= stockRun
    , "owned" .= ownedRun
    , "controls" .= [object ["name" .= variant, "run" .= wrongRun]]
    , "milestone" .= milestone
    , "same_observer_and_scenario_inputs" .= sameInputs
    , "owned_identity_bindings" .= object ["owned" .= candidateBound, "controls" .= [controlBound]]
    , "stock_executed_instructions_in_action_extents" .= stockFetches stock
    , "normalization" .= ("instruction clocks and cores omitted; each store expanded into ascending-address bytes without reordering events; a stored byte of a Command17 word its sender does not define is masked when it is the byte that role stores from that word (the message's byte for stock, zero for owned) and the latest Command17 carried it; a stored byte of the 0x3b0d copy's unwritten word (0x0169d12c..0x0169d12f, sender padding 4..7) is masked when it equals the latest 0x3b0d's byte there; transient reply pointer addresses omitted and contents retained; a declared owned-identity word (owned code or storage, admitted only with cited retained-consumer use) projects to its stock value only when it equals that value (stock) or the declared replacement symbol's address in the lane's own bound symbol table (owned), and any other word refuses the comparison" :: String)
    ]))
