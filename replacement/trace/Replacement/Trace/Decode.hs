{-# LANGUAGE OverloadedStrings #-}
-- | `read-ram` captures of the C1 read plan, with the image's symbols, to typed records. Retained
-- targets resolve to x70view function ranges and shim-register rows. A capture that ends early
-- decodes as far as it goes and names the windows it lacks; the captures of several attaches of one
-- boot (stops: a full plan, then resume plans) decode each on its own and merge window by window.
module Replacement.Trace.Decode
  ( Capture (..), Source (..), readSource, captureName
  , PlanMatch (..), matchPlan
  , Resolution (..), loadResolution, emptyResolution
  , Event (..), CounterValue (..), Gap (..), Decoded (..), CensusEntry (..)
  , BootStamp (..), bootStamps, bootStages, bootSteps
  , decodeSources, decodedJson, hex8, censusReadNote, censusDuringReads, fifoControlSite, fifoControlCounter, liveViewPasses
  ) where

import Control.Monad (forM, forM_, mfilter, when)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), object, withObject, (.:), (.:?), (.=))
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Pair)
import Data.Bits (complement, shiftR, testBit, (.&.), (.|.))
import Data.Functor ((<&>))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (intercalate, isPrefixOf, nub, sort, sortOn, stripPrefix)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, fromMaybe, isJust, isNothing, listToMaybe, mapMaybe)
import qualified Data.Set as Set
import Data.Word (Word8, Word16, Word32)
import qualified Emulation.Sha256 as S
import qualified FujiAF.FirstStage as F
import Numeric (readHex, showHex)
import qualified Replacement.FixedImage.Layout as FL
import Replacement.Trace.Layout
import Replacement.Trace.LiveView
import Replacement.Trace.Plan
import qualified SdRamImage as R
import qualified ShimCatalog as SC
import System.Directory (doesFileExist)
import System.FilePath ((</>))

hex8 :: Word32 -> String
hex8 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

hex4 :: Word16 -> String
hex4 value = "0x" ++ replicate (4 - length digits) '0' ++ digits where digits = showHex value ""

-- | `ram/PPP-AAAAAAAA.bin` (FujiAF.ReadRam `ramCaptureName`).
captureName :: Int -> Word32 -> FilePath
captureName pass address = "ram" </> (pad 3 (show pass) ++ "-" ++ pad 8 (showHex address "") ++ ".bin")
  where pad n s = replicate (n - length s) '0' ++ s

-- | Stock's live-view sample per pass of a `read-ram` capture of a stock plan (LW1R): each window
-- the plan reads at a live-view address and length is found by that address in the capture, never
-- by its position in the plan; passes run from 0 until one holds none of them. A sample's time is
-- its counter window's `ram-read` record in `journal.v1`, when there is one.
liveViewPasses :: [(Int, Word32, Int, String)] -> FilePath -> IO [LiveSample]
liveViewPasses plan directory = do
  let journalPath = directory </> "journal.v1"
  journal <- doesFileExist journalPath
  journalLines <- if journal then map C.unpack . C.lines <$> B.readFile journalPath else pure []
  let records = mapMaybe ramRead journalLines
      emulated = emulatedSessionClock journalLines
  let present = [w | w <- liveViewWindows, any (\(_, a, n, _) -> a == liveAddress w && n == liveBytes w) plan]
      tickOf pass = listToMaybe [t | r <- records, ramPass r == pass, w <- present, liveName w == "reserve", ramAddress r == liveAddress w, Just t <- [ramTick r]]
      go pass = do
        found <- fmap concat $ forM present $ \w -> do
          let path = directory </> captureName pass (liveAddress w)
          exists <- doesFileExist path
          if exists then (\b -> [(liveName w, b)]) <$> B.readFile path else pure []
        if null found then pure [] else ((liveSample (tickOf pass) (`lookup` found)) { sampleEmulatedClock = emulated } :) <$> go (pass + 1)
  go 0

-- | A plan document matched to the plan generated from the symbols: the full window list, the
-- document's windows (full-plan indices, in document order) and, for a resume plan, its start. A
-- plan from an earlier tool whose windows are all windows of a generated plan, in its order, with
-- some left out (windows added since, e.g. the strobe state), matches the
-- smallest such plan: its captures decode with the windows it lacks missing.
data PlanMatch = PlanMatch { matchFull :: [Window], matchGiven :: [Window], matchResumeFrom :: Maybe Int }

matchPlan :: [F.Symbol] -> B.ByteString -> Either String PlanMatch
matchPlan symbols document = do
  given <- parsePlan document
  fulls <- mapM (`planWindows` symbols) [PlanFull, PlanMinimal]
  let shape ws = [(i, windowAddress w, windowBytes w, windowPurpose w) | (i, w) <- zip [0 ..] ws]
      options = [PlanMatch full full Nothing | full <- fulls, shape full == given]
        ++ [ PlanMatch full sub (Just from)
           | full <- fulls, length given < length full, from <- [1 .. length full - 1]
           , Right sub <- [resumePlan from full], length sub == length given, shape sub == given ]
        ++ [PlanMatch full sub Nothing | full <- sortOn length fulls, Just sub <- [older full]]
      older full = go full [(a, n, p) | (_, a, n, p) <- given]
        where
          go _ [] = Just []
          go [] _ = Nothing
          go (w : ws) rows@((a, n, p) : rest)
            | (windowAddress w, windowBytes w, windowPurpose w) == (a, n, p) = (w :) <$> go ws rest
            | otherwise = go ws rows
  case options of
    found : _ -> Right found
    [] -> Left "the plan is neither the plan generated from these symbols, one of its resume plans, nor an older plan whose windows are all among its windows in order"

-- | One pass of one capture directory: the windows it holds, keyed by full-plan index, and each
-- one's `ram-read` time (the journal's clock, ns) when the directory has a journal.
-- `captureEmulatedClock`: the journal's transport kept an emulated session clock.
data Capture = Capture { captureWindows :: M.Map Int B.ByteString, captureTicks :: M.Map Int Integer, captureJournal :: Bool, captureNotes :: [String], captureEmulatedClock :: Bool }

emptyCapture :: Capture
emptyCapture = Capture M.empty M.empty False [] False

-- | The charge label a read of stock's strobe state (`strobeStateAddress`) names: 8, the last
-- trickle poll read the charge done; 9 or 10, trickling with the charge not done; any other state
-- (start-up, the other charge modes) names none.
chargeLabel :: Word32 -> Maybe String
chargeLabel state = case state of
  8 -> Just "charge-done"
  9 -> Just "charge-not-done"
  10 -> Just "charge-not-done"
  _ -> Nothing

-- | Whether a `read-ram` journal's session clock is emulated: its `pass-start` notes give the
-- session clock (`clock-ns`), which on the body is the host's monotonic clock the journal stamps
-- every line with, so the two agree within microseconds; an emulator transport's session clock
-- starts at 1 s and advances 1 us per reading (emulation/EmulatorUsb.hs `emulatedClock`,
-- Xm1KeyPressE2E.hs `guestClock`), far from the host's.
emulatedSessionClock :: [String] -> Bool
emulatedSessionClock = any emulated
  where
    emulated line = case reads line :: [((Int, String, String, String, String), String)] of
      [((1, _, tick, "pass-start", body), _)] -> case (readInteger tick, mapMaybe (stripPrefix "clock-ns=") (splitFields body)) of
        (Just host, clock : _) | Just session <- readInteger clock -> abs (host - session) > 1000000000
        _ -> False
      _ -> False
    readInteger s = case reads s of [(n, "")] -> Just (n :: Integer); _ -> Nothing
    splitFields s = case break (== ';') s of (a, _ : rest) -> a : splitFields rest; (a, []) -> [a]

-- | One attach's `read-ram` output directory and its plan.
data Source = Source { sourceDirectory :: FilePath, sourceMatch :: PlanMatch, sourcePasses :: M.Map Int Capture }

-- | Every pass of a directory. With `journal.v1`, a window counts only when its `ram-read` record
-- names this plan's position, address and length and the file matches its SHA-256; without one (an
-- emulator capture written without the transport), a file of the window's length counts.
readSource :: FilePath -> PlanMatch -> IO Source
readSource directory match = do
  let journalPath = directory </> "journal.v1"
      given = matchGiven match
      byPosition = M.fromList (zip [0 ..] given)
  journal <- doesFileExist journalPath
  passes <- if journal
    then do
      journalLines <- map C.unpack . C.lines <$> B.readFile journalPath
      let records = mapMaybe ramRead journalLines
          emulated = emulatedSessionClock journalLines
      forM (sort (nub (map ramPass records))) $ \pass -> do
        found <- forM [r | r <- records, ramPass r == pass] $ \r -> case M.lookup (ramIndex r) byPosition of
          Just w | windowAddress w == ramAddress r && windowBytes w == ramLength r -> do
            let path = directory </> captureName pass (windowAddress w)
            exists <- doesFileExist path
            if not exists then pure (Left ("journaled window " ++ show (ramIndex r) ++ " has no file")) else do
              bytes <- B.readFile path
              pure $ if B.length bytes == windowBytes w && S.sha256Hex (S.sha256 bytes) == ramSha r
                then Right (windowIndex w, bytes, ramTick r)
                else Left ("window " ++ show (ramIndex r) ++ " differs from its journal record")
          _ -> pure (Left ("journal record " ++ show (ramIndex r) ++ " is not a window of this plan"))
        pure (pass, Capture (M.fromList [(i, b) | Right (i, b, _) <- found]) (M.fromList [(i, t) | Right (i, _, Just t) <- found]) True [e | Left e <- found] emulated)
    else probe given 0
  pure (Source directory match (M.fromList passes))
  where
    probe given pass
      | pass >= 600 = pure []
      | otherwise = do
          found <- forM given $ \w -> do
            let path = directory </> captureName pass (windowAddress w)
            exists <- doesFileExist path
            if not exists then pure Nothing else do
              bytes <- B.readFile path
              pure (if B.length bytes == windowBytes w then Just (windowIndex w, bytes) else Nothing)
          case catMaybes found of
            [] -> pure []
            windows -> ((pass, Capture (M.fromList windows) M.empty False ["no journal.v1: windows taken from files by name and length"] False) :) <$> probe given (pass + 1)

data RamRead = RamRead { ramPass, ramIndex :: Int, ramAddress :: Word32, ramLength :: Int, ramSha :: String, ramTick :: Maybe Integer }

-- | A `journal.v1` line `(1,"camera",tick,"ram-read","pass=P;index=I;address=0x..;length=N;purpose=..;sha256=..")`;
-- the tick is the transport's clock in nanoseconds.
ramRead :: String -> Maybe RamRead
ramRead line = case reads line :: [((Int, String, String, String, String), String)] of
  [((1, "camera", tick, "ram-read", body), _)] -> do
    let (front, sha) = breakLast ";sha256=" body
        fields = splitOn ';' front
    pass <- field "pass=" fields >>= readInt
    index <- field "index=" fields >>= readInt
    address <- field "address=0x" fields >>= readHexWord
    size <- field "length=" fields >>= readInt
    pure (RamRead pass index address size sha (case reads tick of [(n, "")] -> Just n; _ -> Nothing))
  _ -> Nothing
  where
    field prefix fields = case mapMaybe (stripPrefix prefix) fields of (x : _) -> Just x; [] -> Nothing
    readInt s = case reads s of [(n, "")] -> Just n; _ -> Nothing
    readHexWord s = case readHex s of [(n, "")] -> Just n; _ -> Nothing
    splitOn c s = case break (== c) s of (a, _ : rest) -> a : splitOn c rest; (a, []) -> [a]
    breakLast marker s = case [i | i <- [0 .. length s], marker `isPrefixOf` drop i s] of
      [] -> (s, "")
      found -> let i = last found in (take i s, drop (i + length marker) s)

-- | Where retained targets resolve, and what the variant named its sites and counters.
data Resolution = Resolution
  { resolutionFunctions :: M.Map Word32 (Int, String)
  , resolutionShims :: M.Map Word32 [String]
  , resolutionSites :: M.Map Word16 String
  , resolutionCounters :: M.Map Int (String, Maybe Word32)
  -- | Budgeted sites (`xm1_trace::Budgeted`): the counter each one counts in.
  , resolutionBudgets :: [(Word16, Int, String)]
  }

emptyResolution :: Resolution
emptyResolution = Resolution M.empty M.empty M.empty M.empty []

-- | The decomp index's function-range rows (`//build-support:xm1-decomp-index` TSV), every
-- `replacement/*/shims.json` under a repository root, and optionally the variant's site table
-- (`replacement/saclac/c1-sites.json`: `{"sites": [...], "counters": [...]}`). A counter target is
-- a `0x` address or an owned symbol's name, resolved in `symbols` (exactly one row).
loadResolution :: [F.Symbol] -> FilePath -> FilePath -> Maybe FilePath -> IO Resolution
loadResolution symbols rangesPath root sitesPath = do
  ranges <- B.readFile rangesPath >>= either fail pure . R.parseFunctionRanges
  units <- SC.loadUnits root
  SiteTable siteRows counterRows <- maybe (pure (SiteTable [] [])) SC.readJson sitesPath
  counters <- either fail pure $ forM counterRows $ \(CounterRow index name target site) -> case target of
    Just (Left symbol) -> case [F.symbolAddress s | s <- symbols, F.symbolName s == symbol] of
      [address] -> Right (index, name, Just address, site)
      [] -> Left ("counter " ++ show index ++ " target " ++ symbol ++ " is not in the symbols")
      _ -> Left ("counter " ++ show index ++ " target " ++ symbol ++ " has more than one symbol row")
    Just (Right address) -> Right (index, name, Just address, site)
    Nothing -> Right (index, name, Nothing, site)
  pure Resolution
    { resolutionFunctions = M.fromList [(R.rangeAddress r, (R.rangeBytes r, R.rangeName r)) | r <- ranges]
    , resolutionShims = M.fromListWith (++)
        [ (address, [shim])
        | unit <- units, row <- SC.unitRows unit, let SC.ShimId shim = SC.rowId row
        , evidence <- SC.rowEvidence row, SC.GuestAddress address <- SC.evidenceTargets evidence ++ SC.evidenceAddresses evidence ]
    , resolutionSites = M.fromList [(site, name) | SiteRow site name <- siteRows]
    , resolutionCounters = M.fromList [(index, (name, target)) | (index, name, target, _) <- counters]
    , resolutionBudgets = [(site, index, name) | (index, name, _, Just site) <- counters]
    }

data SiteTable = SiteTable [SiteRow] [CounterRow]
instance FromJSON SiteTable where
  parseJSON = withObject "site table" $ \o -> SiteTable <$> o .: "sites" <*> (fromMaybe [] <$> o .:? "counters")

data SiteRow = SiteRow Word16 String
instance FromJSON SiteRow where
  parseJSON = withObject "site" $ \o -> do
    text <- o .: "site"
    name <- o .: "name"
    case hexNumber text of
      Just n | n <= 0xffff -> pure (SiteRow (fromIntegral n) name)
      _ -> fail ("site is not a 16-bit 0x number: " ++ text)

-- | One counter of the variant's map: index (0..511), name, the function a direct-call stub wraps
-- (a `0x` address, or an owned symbol's name), and for a budgeted site the record site it counts.
data CounterRow = CounterRow Int String (Maybe (Either String Word32)) (Maybe Word16)
instance FromJSON CounterRow where
  parseJSON = withObject "counter" $ \o -> do
    index <- o .: "counter"
    name <- o .: "name"
    targetText <- o .:? "target"
    siteText <- o .:? "budget_site"
    when (index < 0 || index >= counterCapacity) (fail ("counter outside 0.." ++ show (counterCapacity - 1) ++ ": " ++ show index))
    target <- case targetText of
      Nothing -> pure Nothing
      Just text | Just n <- hexNumber text, n <= 0xffffffff -> pure (Just (Right (fromIntegral n)))
      Just text@('0' : 'x' : _) -> fail ("counter target is not a 32-bit 0x number: " ++ text)
      Just "" -> fail "counter target is empty"
      Just symbol -> pure (Just (Left symbol))
    site <- case siteText of
      Nothing -> pure Nothing
      Just text | Just n <- hexNumber text, n <= 0xffff -> pure (Just (fromIntegral n))
      Just text -> fail ("budget site is not a 16-bit 0x number: " ++ text)
    pure (CounterRow index name target site)

hexNumber :: String -> Maybe Integer
hexNumber ('0' : 'x' : digits) | [(n, "")] <- readHex digits = Just n
hexNumber _ = Nothing

functionAt :: Resolution -> Word32 -> Maybe (Word32, Int, String)
functionAt resolution address = case M.lookupLE address (resolutionFunctions resolution) of
  Just (start, (bytes, name)) | toInteger address < toInteger start + toInteger bytes -> Just (start, bytes, name)
  _ -> Nothing

-- | One accepted record, typed for comparison.
data Event = Event
  { eventCore :: Int, eventRing :: String, eventIndex :: Integer, eventClock :: Word32, eventSite :: Word16
  , eventKind :: String, eventContext :: Word8, eventWords :: (Word32, Word32), eventTrusted :: Bool
  , eventInterface :: String, eventResult :: Maybe String, eventDetail :: [Pair]
  }

instance ToJSON Event where
  toJSON e = object $
    [ "core" .= eventCore e, "ring" .= eventRing e, "index" .= eventIndex e, "clock" .= eventClock e
    , "site" .= hex4 (eventSite e), "kind" .= eventKind e, "context" .= eventContext e
    , "words" .= [hex8 (fst (eventWords e)), hex8 (snd (eventWords e))], "trusted" .= eventTrusted e
    , "interface" .= eventInterface e, "result" .= eventResult e ] ++ eventDetail e

instance FromJSON Event where
  parseJSON = withObject "event" $ \o -> do
    site <- o .: "site"
    wordTexts <- o .: "words"
    let number text = case text of '0' : 'x' : digits | [(n, "")] <- readHex digits -> pure n; _ -> fail ("not a hex number: " ++ text)
    siteNumber <- number site
    wordsRead <- mapM number wordTexts
    pair <- case wordsRead of [a, b] -> pure (a, b); _ -> fail "an event has two words"
    Event <$> o .: "core" <*> o .: "ring" <*> o .: "index" <*> o .: "clock" <*> pure siteNumber <*> o .: "kind"
      <*> o .: "context" <*> pure pair <*> o .: "trusted" <*> o .: "interface" <*> o .:? "result" <*> pure []

data CounterValue = CounterValue
  { counterCore :: Int, counterIndex :: Int, counterLabel :: String, counterTarget :: Maybe String, counterValue :: Word32 }

instance ToJSON CounterValue where
  toJSON c = object ["core" .= counterCore c, "index" .= counterIndex c, "name" .= counterLabel c, "target" .= counterTarget c, "value" .= counterValue c]

instance FromJSON CounterValue where
  parseJSON = withObject "counter" $ \o -> CounterValue <$> o .: "core" <*> o .: "index" <*> o .: "name" <*> o .:? "target" <*> o .: "value"

-- | Per core: whether keep-first filled, the wrapping records lost to overwriting or to writes during
-- a read, and whether every capture that supplied wrapping records bracketed them.
data Gap = Gap { gapCore :: Int, gapKeepFull :: Bool, gapWrappingLost :: Integer, gapBracketed :: Bool }

instance ToJSON Gap where
  toJSON g = object ["core" .= gapCore g, "keep_first_full" .= gapKeepFull g, "wrapping_lost" .= gapWrappingLost g, "bracketed" .= gapBracketed g]

instance FromJSON Gap where
  parseJSON = withObject "gap" $ \o -> Gap <$> o .: "core" <*> o .: "keep_first_full" <*> o .: "wrapping_lost" <*> o .: "bracketed"

-- | `decodedUnexpected`: an UNEXPECTED event the decode itself found (task 1's stack low end
-- touched, a handler mark above 3,072 B, a lens-link refusal or open link, or the startup mode
-- below). `decodedStopNow`: a handler mark of the whole 4,096 B area (a nest reached its bottom),
-- or the UI's startup mode or pending mode at 8 (the firmware-update screen), which stops the
-- session at once, without finishing the read. `decodedHandlerLine`: core 0's handler mark and
-- its reading (predicted, a third level joined, UNEXPECTED, or the full area).
-- `decodedTerminal`: the first-line alerts when the unit halted or panicked or a CPU exception was
-- recorded at any stop, ending with the operator's instruction; empty otherwise.
data Decoded = Decoded
  { decodedEvents :: [Event], decodedCounters :: [CounterValue], decodedGaps :: [Gap], decodedCensus :: Maybe [CensusEntry]
  , decodedMissing :: [Window], decodedSources :: M.Map Int Int, decodedStopNames :: [FilePath], decodedUnexpected, decodedStopNow :: Bool
  , decodedHandlerLine :: Maybe String, decodedTerminal :: [String], decodedLiveView :: [String], decodedRest :: [Pair] }

-- | A handler mark's tier above the predicted reading (`handlerTier` in `decodeSources`).
data HandlerTier = HandlerThirdLevel | HandlerUnexpected | HandlerFullArea deriving (Eq, Ord)

-- | A unit halt as one stop's read shows it; fields the read lacks are `Nothing`.
data TerminalHalt = TerminalHalt
  { terminalHaltCore :: Maybe Int, terminalHaltTask, terminalHaltClass, terminalHaltEntry, terminalHaltArgument, terminalHaltPc :: Maybe Word32 }

-- | A panic as one stop's read shows it: its core, task and pc, or the bank record's location.
data TerminalPanic = TerminalPanic
  { terminalPanicCore :: Maybe Int, terminalPanicTask, terminalPanicPc, terminalPanicLocation :: Maybe Word32, terminalPanicSource :: String }

-- | What the operator does once the read shows the unit halted, panicked or faulted.
operatorLine :: String
operatorLine = "OPERATOR: no further keys, no power switch; if the minimal plan completed, run the full plan once; then take the battery out"

-- | The task id of a terminal mark (running task record, bit 0 the panic flag) on `core`: the
-- kernel's task records, A 0x4005ff0c / B 0x400efecc, 120 of 0x38 bytes, task N at index N-1
-- (replacement/media_permit/rtos_slot_contracts.json).
taskOfMark :: Int -> Word32 -> Maybe Word32
taskOfMark core mark =
  let record = mark .&. complement 1
      base = if core == 0 then 0x4005ff0c else 0x400efecc
      offset = record - base
  in if record >= base && offset `mod` 0x38 == 0 && offset `div` 0x38 < 120 then Just (offset `div` 0x38 + 1) else Nothing

-- | The FIFO-control guard's site and counter (replacement/saclac/c1-sites.json; the guard in
-- replacement/persistence_guard/src/lib.rs ENTRIES).
fifoControlSite :: Word16
fifoControlSite = 0x0397

-- | C1's lens guard over lens communication's link open (persistence_guard `LensLinkOpen`).
lensLinkSite :: Word16
lensLinkSite = 0x0398

fifoControlCounter :: Int
fifoControlCounter = 435

-- | The unit halt record's entry and class words by name: `UnitEntry` and `HaltClass` in
-- replacement/menu_engine/src/halt.rs, passed to `rb_unit_halt(entry, class, argument)`, which
-- stores them at +4 and +8 (replacement/menu_engine/adapter/entry.S).
unitEntryName, haltClassName :: Word32 -> Maybe String
unitEntryName n = lookup n (zip [1 ..] ["Modal", "MenuDispatch", "Tree", "Picker", "Pane", "FrameStep", "DrawRoot", "Presenter", "HeapBreak"])
haltClassName n = lookup n
  [ (1, "MachineId"), (2, "Caller"), (3, "ReportRange"), (4, "EngineState"), (6, "PresenterEvent"), (7, "PresenterNode")
  , (8, "EngineBusy"), (9, "EngineStackGuard"), (10, "HeapCeiling") ]

-- | `n (Name)`, or `n (not named)` for a value the bank does not define.
withName :: (Word32 -> Maybe String) -> Word32 -> String
withName name n = show n ++ " (" ++ fromMaybe "not named" (name n) ++ ")"

-- | The serial channel whose base a contaminated FIFO-control value carries, when the value less
-- the 0x3311 the writer ORs in is a channel base (0xfff84000 + 0x40 × channel, channels 0..2:
-- replacement/power_lifecycle/src/serial_driver.rs, replacement/lens_transport/src/wire.rs). An
-- inference: the interrupted register that became the local was likely that base.
residueChannel :: Word32 -> Maybe (Int, Word32)
residueChannel value = listToMaybe [(channel, base) | (channel, base) <- zip [0 ..] [0xfff84000, 0xfff84040, 0xfff84080], value .&. complement 0x3311 == base]

nubOrdOn :: Ord k => (a -> k) -> [a] -> [a]
nubOrdOn key = go Set.empty
  where
    go _ [] = []
    go seen (x : rest) = let k = key x in if Set.member k seen then go seen rest else x : go (Set.insert k seen) rest

decodedJson :: Decoded -> Value
decodedJson d = object $
  [ "schema" .= (1 :: Int)
  , "missing_windows" .= [object ["index" .= windowIndex w, "address" .= hex8 (windowAddress w), "length" .= windowBytes w, "purpose" .= windowPurpose w] | w <- decodedMissing d]
  , "window_sources" .= [ object ["capture" .= k, "stop" .= (decodedStopNames d !! k), "first" .= a, "last" .= b]
                        | (k, a, b) <- runs (M.toAscList (decodedSources d)) ]
  , "events" .= decodedEvents d, "counters" .= decodedCounters d, "gaps" .= decodedGaps d
  , "census" .= decodedCensus d, "census_note" .= censusReadNote ]
  ++ decodedRest d
  where
    runs ((i, k) : rest) = go k i i rest
    runs [] = []
    go k a b ((i, k') : rest) | k' == k && i == b + 1 = go k a i rest
                              | otherwise = (k, a, b) : go k' i i rest
    go k a b [] = [(k, a, b)]

-- | Bytes of `[address, address + size)` from captured windows, when all captured.
bytesOf :: [(Word32, B.ByteString)] -> Word32 -> Int -> Maybe B.ByteString
bytesOf windows address size = go address size
  where
    go _ 0 = Just B.empty
    go at left = case [ (w, bytes) | (w, bytes) <- windows, w <= at, toInteger at < toInteger w + toInteger (B.length bytes) ] of
      (w, bytes) : _ -> do
        let offset = fromIntegral (at - w)
            piece = B.take left (B.drop offset bytes)
        rest <- go (at + fromIntegral (B.length piece)) (left - B.length piece)
        pure (piece <> rest)
      [] -> Nothing

capturedIn :: [Window] -> Capture -> Role -> [(Word32, B.ByteString)]
capturedIn windows capture role =
  [(windowAddress w, bytes) | w <- windows, windowRole w == role, Just bytes <- [M.lookup (windowIndex w) (captureWindows capture)]]

wholeIn :: [Window] -> Capture -> Role -> Maybe B.ByteString
wholeIn windows capture role = case [w | w <- windows, windowRole w == role] of
  [] -> Nothing
  ws@(first : _) -> bytesOf (capturedIn windows capture role) (windowAddress first) (sum (map windowBytes ws))

-- | Pass `pass` of each capture (stop), in the order given (the attach order of one boot). Each stop
-- decodes on its own under `stops` (status, panic records, counters and their change since the
-- stop before, exception records, stack marks, refusal-area counts). The merge takes each window
-- from the latest stop that holds it. Ring records are judged against the trace header and status
-- re-read of the capture they come from: a keep-first slot counts when its index is below the
-- committed count that capture read before its ring windows, or when a later pass of the same
-- capture confirms it; otherwise it is reported unconfirmed. Keep-first records come from the first
-- stop that holds them, wrapping records from every stop. Captures that disagree on the image or
-- boot, or that cannot be tied to one boot, are refused. `image` is the booted SD RAM image (offset
-- = RAM address): census entries resolve through its stock tables, and captured table and
-- bank-record words are checked against it.
decodeSources :: Resolution -> [F.Symbol] -> Maybe B.ByteString -> [Window] -> Int -> [Source] -> Either String Decoded
decodeSources resolution symbols image windows pass sources = do
  when (null sources) (Left "no capture")
  when (null windows) (Left "empty plan")
  traceSymbol <- F.lookupSymbol symbols "XM1_TRACE"
  let numbered = zip [0 :: Int ..] sources
      chosen s = M.findWithDefault emptyCapture pass (sourcePasses s)
      laterOf s = [(p, c) | (p, c) <- M.toAscList (sourcePasses s), p > pass]
      windowSource = M.fromList
        [ (windowIndex w, found)
        | w <- windows, Just found <- [listToMaybe (reverse [(k, b) | (k, s) <- numbered, Just b <- [M.lookup (windowIndex w) (captureWindows (chosen s))]])] ]
      merged = Capture (M.map snd windowSource) M.empty True [] False
      captured = capturedIn windows merged
      whole = wholeIn windows merged
      missing = [w | w <- windows, not (M.member (windowIndex w) windowSource)]
      base = F.symbolAddress traceSymbol
      alias = uncachedAlias base
      headerOf c = wholeIn windows c TraceHead >>= \bytes -> either (const Nothing) (\h -> Just (h, bytes)) (parseHeader bytes)
      statusesOf c = parseStatuses . B.take (coreCount * statusStride) . B.drop statusOffset . snd <$> headerOf c
      againOf c = parseStatuses <$> wholeIn windows c StatusAgain
      headError = listToMaybe [e | (_, s) <- numbered, Just bytes <- [wholeIn windows (chosen s) TraceHead], Left e <- [parseHeader bytes]]
      keepSlot core c i = do
        bytes <- bytesOf (capturedIn windows c (KeepFirst core)) (alias + fromIntegral (keepOffset core + recordBytes * i)) recordBytes
        let record = parseRecord bytes
        if recordKindByte record /= 0 && isJust (kindFromByte (recordKindByte record)) then Just record else Nothing
      committedIn core c = (\ss -> min keepCapacity (fromIntegral (keepCommitted (ss !! core)))) <$> statusesOf c
      refusalSlot core c i = do
        bytes <- bytesOf (capturedIn windows c Refusals) (alias + fromIntegral (refusalOffset + core * refusalStride + recordBytes * i)) recordBytes
        let record = parseRecord bytes
        if recordKindByte record /= 0 && isJust (kindFromByte (recordKindByte record)) then Just record else Nothing
      refusalCommittedIn core c = (\ss -> min refusalSlots (fromIntegral (refusalCommitted (ss !! core)))) <$> statusesOf c
      refusalCountsIn c = parseRefusalCounts <$> bytesOf (capturedIn windows c Refusals) (alias + fromIntegral refusalCountsOffset) (4 * 2 * coreCount)
      heads = [(k, h) | (k, s) <- numbered, Just (h, _) <- [headerOf (chosen s)]]
  forM_ heads $ \(k, h) -> when (headerBase h /= base)
    (Left ("capture " ++ show k ++ ": trace header base " ++ hex8 (headerBase h) ++ " is not XM1_TRACE " ++ hex8 base))
  sameBoot <- if length sources < 2 then pure [] else do
    let label k = "capture " ++ show k ++ " (" ++ sourceDirectory (snd (numbered !! k)) ++ ")"
        identity h = (headerBuildId h, headerClockSource h, headerClockHz h, headerClockModulus h, headerInitClock h)
        agree name values = case nub [v | (_, v) <- values] of
          _ : _ : _ -> Left ("captures come from different images or boots: " ++ name ++ " differs between " ++ unwords [label k | (k, _) <- values])
          _ -> Right [name ++ " equal in " ++ show (length values) ++ " captures" | length values > 1]
    forM_ numbered $ \(k, s) -> when (isNothing (headerOf (chosen s)))
      (Left (label k ++ " lacks the trace header, so it cannot be tied to the other captures' boot"))
    a <- agree "trace build id, clock provenance and initialisation clock" [(k, identity h) | (k, h) <- heads]
    b <- agree "bank record header" [(k, bytes) | (k, s) <- numbered, Just bytes <- [wholeIn windows (chosen s) BankRecord]]
    c <- fmap concat $ forM [0 .. coreCount - 1] $ \core ->
      agree ("core " ++ show core ++ " initialisation record") [(k, r) | (k, s) <- numbered, Just r <- [keepSlot core (chosen s) 0]]
    d <- agree "boot log" [(k, bytes) | (k, s) <- numbered, Just bytes <- [wholeIn windows (chosen s) BootLog]]
    forM_ [0 .. coreCount - 1] $ \core -> forM_ [0 .. keepCapacity - 1] $ \i ->
      agree ("core " ++ show core ++ " committed keep-first slot " ++ show i)
        [(k, r) | (k, s) <- numbered, Just n <- [committedIn core (chosen s)], i < n, Just r <- [keepSlot core (chosen s) i]]
    forM_ [0 .. coreCount - 1] $ \core -> forM_ [0 .. refusalSlots - 1] $ \i ->
      agree ("core " ++ show core ++ " committed refusal slot " ++ show i)
        [(k, r) | (k, s) <- numbered, Just n <- [refusalCommittedIn core (chosen s)], i < n, Just r <- [refusalSlot core (chosen s) i]]
    let statuses = [(k, ss) | (k, s) <- numbered, Just ss <- [statusesOf (chosen s)]]
        progress = [ (k, core) | ((_, older), (k, newer)) <- zip statuses (drop 1 statuses), core <- [0 .. coreCount - 1]
                   , let o = older !! core; n = newer !! core
                   , not (keepCommitted o <= keepCommitted n && wrapWritten o <= wrapWritten n && panics o <= panics n
                          && refusalCommitted o <= refusalCommitted n && milestones o .&. milestones n == milestones o) ]
    case progress of
      (k, core) : _ -> Left (label k ++ ": core " ++ show core ++ "'s status is behind the capture before it, so the captures are not one boot's attaches in order")
      [] -> pure ()
    pure (a ++ b ++ c ++ d ++ ["status counters non-decreasing in capture order"])
  let coreEvents core =
        let perSource = [(k, s, c, ss !! core) | (k, s) <- numbered, let c = chosen s, Just ss <- [statusesOf c]]
            keepEvent i = listToMaybe (catMaybes
                [ case keepSlot core c i of
                    Just record | i < min keepCapacity (fromIntegral (keepCommitted status)) -> Just (event core "keep-first" (toInteger i) True record ["capture" .= k])
                    Just _ -> case [ (p, r) | (p, later) <- laterOf s, Just n <- [committedIn core later], i < n, Just r <- [keepSlot core later i] ] of
                      (p, r) : _ -> Just (event core "keep-first" (toInteger i) True r ["capture" .= k, "confirmed_in_pass" .= p])
                      [] -> Nothing
                    Nothing -> Nothing
                | (k, s, c, status) <- perSource ])
              `orElse` listToMaybe [ event core "keep-first" (toInteger i) False record ["capture" .= k, "unconfirmed" .= True]
                                   | (k, _, c, _) <- perSource, Just record <- [keepSlot core c i] ]
            keep = mapMaybe keepEvent [0 .. keepCapacity - 1]
            wrapOf (k, _, c, status) =
              let before = toInteger (wrapWritten status)
                  bracket = (\again -> toInteger (wrapWritten (again !! core)) + 1) <$> againOf c
                  accepted = maybe (wrappingAccepted before before) (wrappingAccepted before) bracket
                  records = [ (index, event core "wrapping" index (isJust bracket) record { recordKindByte = kindByte .&. 0x7f } ["capture" .= k])
                            | index <- accepted
                            , Just bytes <- [bytesOf (capturedIn windows c (Wrapping core)) (alias + fromIntegral (wrapOffset core + recordBytes * fromIntegral (index `mod` fromIntegral wrapCapacity))) recordBytes]
                            , let record = parseRecord bytes; kindByte = recordKindByte record
                            , kindByte .&. 0x7f /= 0, kindByte `shiftR` 7 == lapOf index
                            , isJust (kindFromByte (kindByte .&. 0x7f)) ]
              in (records, case accepted of (first : _) -> first; [] -> before, isJust bracket)
            wraps = map wrapOf perSource
            wrapping = M.elems (M.fromListWith (\_ earlier -> earlier) (concat [r | (r, _, _) <- wraps]))
            contributing = [(lost, bracketed) | (r, lost, bracketed) <- wraps, not (null r)]
            gap = if null perSource then Nothing else Just (Gap core
              (or [toInteger (keepClaimed status) >= toInteger keepCapacity | (_, _, _, status) <- perSource])
              (minimum (map (\(_, lost, _) -> lost) wraps))
              (all snd contributing))
        in (keep ++ wrapping, gap)
      eventsAndGaps = map coreEvents [0 .. coreCount - 1]
      counterRead c core index = flip word32At 0 <$> bytesOf (capturedIn windows c (Counters core)) (alias + fromIntegral (counterOffset core + 4 * index)) 4
      counterNamed core index value =
        let (name, target) = M.findWithDefault (counterName index, Nothing) index (resolutionCounters resolution)
        in CounterValue core index name (hex8 <$> target) value
      countersIn c = [ counterNamed core index value
                     | core <- [0 .. coreCount - 1], index <- [0 .. counterCapacity - 1]
                     , Just value <- [counterRead c core index], value /= 0 ]
      counters = countersIn merged
      event core ring index trusted record extra =
        let e = typedEvent resolution core ring index trusted record in e { eventDetail = eventDetail e ++ extra }
      haltWords name = do
        symbol <- either (const Nothing) Just (F.lookupSymbol symbols name)
        bytes <- whole (HaltRecord name)
        pure (object ["symbol" .= name, "address" .= hex8 (F.symbolAddress symbol), "words" .= wordsOf bytes])
      wordsOf b = [hex8 (word32At b i) | i <- [0, 4 .. B.length b - 4]]
      -- Each core's panic record of the latest stop: the first panic (the cause) and the count.
      panicRecords = maybe [] (\(_, bytes) -> [p | p <- parsePanics (B.take (coreCount * panicStride) (B.drop panicOffset bytes)), panicMagicWord p == panicMagic]) (headerOf merged)
      panicsJson = [ panicJson resolution p `withFields` ["ring_records" .= length [() | e <- allEvents, eventCore e == fromIntegral (panicCore p), eventKind e == "panic"]]
                   | p <- panicRecords ]
      withFields (Object o) extra = Object (o <> KM.fromList extra)
      withFields v _ = v
      -- Base's unit halt record (HaltPark's keep-first layout): RBHL, then the first halt's entry,
      -- class, argument and caller lr (entry written last, nonzero once halted), then at +20 the
      -- count of later halts; a 20-byte record has no count.
      unitHalt = whole (HaltRecord "rb_unit_halt_record") >>= \b -> if B.length b < 20 then Nothing else
        let w i = word32At b (4 * i)
            halted = w 1 /= 0
            later = if B.length b >= 24 then Just (w 5) else Nothing
        in Just (halted, later, object
          [ "magic_ok" .= (w 0 == 0x4c484252), "halted" .= halted
          , "cause" .= (if halted then Just (object ["entry" .= w 1, "entry_name" .= unitEntryName (w 1), "class" .= w 2, "class_name" .= haltClassName (w 2), "argument" .= hex8 (w 3), "caller_lr" .= code resolution (w 4)]) else Nothing)
          , "later_halts" .= later
          , "layout" .= (if isJust later then "keep-first: the first halt's words, then the count of later halts at +20" else "20 bytes, no count of later halts" :: String) ])
      terminalWord = flip word32At 0 <$> whole (HaltRecord "rb_unit_terminal")
      terminalMark = whole (HaltRecord "rb_unit_terminal_mark") >>= \b -> if B.length b < 4 * coreCount then Nothing else Just [word32At b (4 * core) | core <- [0 .. coreCount - 1]]
      lane t core = (t `shiftR` (8 * core)) .&. 0xff
      -- Whether the unit halted or panicked, per stop: base's halt record (RBHL, entry nonzero), the
      -- trace's panic records (XMPN), the bank's panic record (RBPN, location nonzero) and the
      -- terminal word with each entered core's mark (bit 0 set when that entry was a panic).
      terminalAt c =
        let kept name = wholeIn windows c (HaltRecord name) >>= \b -> if B.length b >= 20 && word32At b 4 /= 0 then Just b else Nothing
            haltKept = kept "rb_unit_halt_record"
            bankPanic = kept "rb_unit_panic_record"
            word = flip word32At 0 <$> wholeIn windows c (HaltRecord "rb_unit_terminal")
            markWords = wholeIn windows c (HaltRecord "rb_unit_terminal_mark") >>= \b ->
              if B.length b < 4 * coreCount then Nothing else Just [word32At b (4 * core) | core <- [0 .. coreCount - 1]]
            entered = [(core, (!! core) <$> markWords) | Just t <- [word], core <- [0 .. coreCount - 1], lane t core /= 0]
            traced = maybe [] (\(_, bytes) -> [p | p <- parsePanics (B.take (coreCount * panicStride) (B.drop panicOffset bytes)), panicMagicWord p == panicMagic]) (headerOf c)
            panicked = not (null traced) || isJust bankPanic
            haltCores = [core | (core, mark) <- entered, maybe (not panicked) (\m -> m .&. 1 == 0) mark]
            panicCores = [core | (core, Just m) <- entered, m .&. 1 == 1]
            markTask core = lookup core entered >>= id >>= taskOfMark core
            haltWord i = flip word32At (4 * i) <$> haltKept
            halt = if isNothing haltKept && null haltCores then Nothing else
              let core = listToMaybe haltCores
              in Just (TerminalHalt core (core >>= markTask) (haltWord 2) (haltWord 1) (haltWord 3) (haltWord 4))
            tracedCores = [fromIntegral (panicCore p) | p <- traced]
            panics =
              [ TerminalPanic (Just core) (if panicTask p /= 0 then Just (panicTask p) else markTask core) (Just (panicPc p)) Nothing "trace panic record (XMPN)"
              | p <- traced, let core = fromIntegral (panicCore p) ]
              ++ [ TerminalPanic (Just core) (markTask core) Nothing (flip word32At 4 <$> bankPanic) "terminal mark"
                 | core <- panicCores, core `notElem` tracedCores ]
              ++ [ TerminalPanic Nothing Nothing Nothing (Just (word32At b 4)) "bank panic record (RBPN)"
                 | null traced, null panicCores, Just b <- [bankPanic] ]
        in (halt, panics)
      terminalStops = [(k, terminalAt (chosen s)) | (k, s) <- numbered]
      firstHalt = listToMaybe [(k, h) | (k, (Just h, _)) <- terminalStops]
      firstPanics = M.elems (M.fromListWith (\_ earlier -> earlier) [(terminalPanicCore p, (k, p)) | (k, (_, ps)) <- terminalStops, p <- ps])
      unknown :: Show a => Maybe a -> String
      unknown = maybe "?" show
      haltAlert (k, h) = "C1 HALTED at stop " ++ show k ++ ": unit halt class " ++ maybe "?" (withName haltClassName) (terminalHaltClass h) ++ ", task " ++ unknown (terminalHaltTask h)
        ++ ", core " ++ unknown (terminalHaltCore h) ++ ", pc " ++ maybe "?" hex8 (terminalHaltPc h)
      panicAlert (k, p) = "C1 PANIC at stop " ++ show k ++ ": core " ++ unknown (terminalPanicCore p) ++ ", task " ++ unknown (terminalPanicTask p)
        ++ ", pc " ++ maybe ("?" ++ maybe "" (\l -> " (bank panic record: location " ++ hex8 l ++ ")") (terminalPanicLocation p)) hex8 (terminalPanicPc p)
      exceptionAlerts =
        [ "CPU EXCEPTION on core " ++ show core ++ ": " ++ exceptionTypeName (exceptionType e) ++ " at pc " ++ hex8 (exceptionPc e)
          ++ " (" ++ show (exceptionCount e) ++ " in all)"
        | (core, e) <- zip [0 :: Int ..] exceptions, exceptionMagicWord e == exceptionMagic ]
      terminalHeads = map haltAlert (maybe [] pure firstHalt) ++ map panicAlert firstPanics ++ exceptionAlerts
      terminalAlerts = terminalHeads ++ [operatorLine | not (null terminalHeads)]
      terminalJson = object
        [ "halted" .= fmap (\(k, h) -> object
            [ "stop" .= k, "core" .= terminalHaltCore h, "task" .= terminalHaltTask h, "class" .= terminalHaltClass h, "class_name" .= (terminalHaltClass h >>= haltClassName)
            , "entry" .= terminalHaltEntry h, "entry_name" .= (terminalHaltEntry h >>= unitEntryName)
            , "argument" .= (hex8 <$> terminalHaltArgument h), "pc" .= (hex8 <$> terminalHaltPc h) ]) firstHalt
        , "panics" .= [ object
            [ "stop" .= k, "core" .= terminalPanicCore p, "task" .= terminalPanicTask p, "pc" .= (hex8 <$> terminalPanicPc p)
            , "bank_location" .= (hex8 <$> terminalPanicLocation p), "from" .= terminalPanicSource p ]
          | (k, p) <- firstPanics ]
        , "stops" .= [object ["stop" .= k, "halted" .= isJust h, "panicked" .= not (null ps)] | (k, (h, ps)) <- terminalStops]
        , "operator" .= (if null terminalHeads then Nothing else Just operatorLine)
        , "meaning" .= ("the first stop at which the unit halt record (RBHL), a panic record (the trace's XMPN, the bank's RBPN) or the terminal word with its marks shows the unit halted or panicked; task from the terminal mark (the running task record, A 0x4005ff0c / B 0x400efecc, stride 0x38, task N at N-1) unless the panic record names it; halt pc is the halt's caller lr. With the park, live view keeps running after a halt, so this read is the detector; exit status 3" :: String) ]
      -- The 30 s auto power-off override (FUN_00d0bf78, x70view c44204c8c1 tu_00d0b9d0.c:206):
      -- armed when [0x956b8c] == 1, [0x9500ec] == 3 and the byte [0x96b465] != 1.
      powerOffIn c = do
        let cell name = flip word32At 0 <$> wholeIn windows c (AutoPowerOff name)
        a <- cell "0x956b8c"
        b <- cell "0x9500ec"
        byte <- (\w -> (w `shiftR` 8) .&. 0xff) <$> cell "0x96b465"
        pure (a, b, byte, a == 1 && b == 3 && byte /= 1)
      powerOffState armed = if armed then "30 s auto power-off override ARMED" else "disarmed" :: String
      powerOffFields (a, b, byte, armed) = ["read" .= True, "0x956b8c" .= hex8 a, "0x9500ec" .= hex8 b, "0x96b465" .= byte, "armed" .= armed, "state" .= powerOffState armed]
      powerOffStops = [(k, s, powerOffIn (chosen s)) | (k, s) <- numbered]
      -- Stock's live-view pool at each stop: the sample taken with the status and the one after
      -- the rings, against each other and against the previous stop's last sample; the completion
      -- lag of the stop's last read against the read before it, timed by the journal; Root's
      -- cycles per output frame and display interrupts per input frame between the stop's two
      -- reads and since the stop before.
      liveIn c sample = (liveSample
        (listToMaybe [t | w <- windows, windowRole w == LiveView sample "reserve", Just t <- [M.lookup (windowIndex w) (captureTicks c)]])
        (\name -> wholeIn windows c (LiveView sample name)))
        { sampleRootCycles = lastWord (wholeIn windows c (RootCycles sample))
        , sampleCommits = sum <$> mapM (\core -> lastWord (wholeIn windows c (ScanoutCommits sample core))) [0 .. coreCount - 1]
        , sampleEmulatedClock = captureEmulatedClock c }
      lastWord bytes = (\b -> word32At b (B.length b - 4)) <$> mfilter ((>= 4) . B.length) bytes
      liveStops = [(k, liveIn (chosen s) 0, liveIn (chosen s) 1) | (k, s) <- numbered]
      liveRead sample = isJust (samplePool sample)
      latestOf (_, a, b) = if liveRead b then Just b else if liveRead a then Just a else Nothing
      firstOf' (_, a, b) = if liveRead a then Just a else if liveRead b then Just b else Nothing
      -- The frame ratios over one interval, together: the completion lag, Root cycles per output
      -- frame, display interrupts per input frame.
      ratios what before after = "; " ++ what ++ ": " ++ intercalate "; " (lagText (Just before) after : catMaybes [cyclesPerFrameText before after, commitsPerFrameText before after])
      stopLines =
        [ ( "live view at stop " ++ show k ++ ": " ++ sampleText first
              ++ (if both || isJust previous then "" else "; " ++ lagText Nothing first)
              ++ (if both then "; " ++ changeText "the capture's two samples" a b else "")
              ++ maybe "" (\(k', before) -> "; " ++ changeText ("stop " ++ show k' ++ " and this one") before first) previous
              ++ concat ["; " ++ t ++ " between the capture's two reads" | both, Just t <- [frameRateText a b]]
              ++ (if both then ratios "between the capture's two reads" a b else "")
              ++ concat [ratios ("between stop " ++ show k' ++ " and this one") before first | Just (k', before) <- [previous]]
          , [ (isJust (cyclesPerFrameText x y), isJust (commitsPerFrameText x y))
            | (x, y) <- [(a, b) | both] ++ [(before, first) | Just (_, before) <- [previous]] ] )
        | (prior, cur@(k, a, b)) <- zip (Nothing : map Just liveStops) liveStops
        , Just first <- [firstOf' cur]
        , let previous = prior >>= \p@(k', _, _) -> (,) k' <$> latestOf p
              both = liveRead a && liveRead b ]
      printed = concatMap snd stopLines
      liveLines = map fst stopLines ++ [rootCyclesNote | any fst printed] ++ [commitsNote | any snd printed]
      liveJson = object
        [ "stops" .= [ object ["stop" .= k, "first_sample" .= liveSampleJson a, "second_sample" .= liveSampleJson b] | (k, a, b) <- liveStops, liveRead a || liveRead b ]
        , "lines" .= liveLines
        , "meaning" .= ("stock's live-view output pool (0x016fed28, 7 records: 5 displayed, 6 previous, 3/2 output done, 1 in use, 0x1b unused, 0 free, 0xd rotate) and pipeline words (block 0x016fec34), the display request block 0x0169b458 and the main-plane shadow 0x0096bb9c, read with the status and again after the rings at every stop. HOLD: a displayed record and a free or unused one; ROTATE: no free or unused record, output stalled. Live-view frame rate = the refills' advance between the stop's two reads over the journal's host time between them, with the frame period it implies in 12 MHz board ticks; within 10% of 400,000 ticks it matches the FujiMod pin's model (30 fps), within 10% of 200,000 upstream's X-M1 body model (60 fps). Per interval (the stop's two reads, and the previous stop's last read against this stop's first) one segment gives three ratios: the completion lag = refills (blk+0x444c) less output completions (blk+0x4450), against the interval's start over the journal's time between them, bounded while within the pool's 7 records or not rising (completions keep up), growing once past them and rising (completions fall behind, as in the emulator); Root cycles per output frame = the change in root_cycles over the change in output completions; display interrupts per input frame = the change in scanout_commits over the change in refills. " ++ rootCyclesNote ++ ". " ++ commitsNote ++ ". Information only (DisplayPlane; x70view c44204c8c1 tu_0103b1e8.c/tu_01031c54.c NONMATCHING)" :: String) ]
      powerOffJson = object
        ( maybe ["read" .= False] powerOffFields (powerOffIn merged)
          ++ [ "stops" .= [object (["stop" .= k, "directory" .= sourceDirectory s] ++ maybe ["read" .= False] powerOffFields cells) | (k, s, cells) <- powerOffStops]
             , "meaning" .= ("the 30 s auto power-off override is armed when [0x956b8c] == 1, [0x9500ec] == 3 and the byte [0x96b465] != 1 (FUN_00d0bf78, exact C at x70view c44204c8c1 tu_00d0b9d0.c:206; HaltReach); a warning, not UNEXPECTED; the top-level values are the latest stop's" :: String) ] )
      lens = [(name, whole (Lens name)) | (name, _, _, _) <- lensWindows]
      lensWord name = lookup name lens >>= fmap (`word32At` 0)
      flag = flip word32At 0 <$> whole Flag
      route = case flag of
        Just 1 -> "sd"
        Just 0 -> "nand"
        _ -> "unknown" :: String
      bank = whole BankRecord
      logHeader = whole LogHeader
      slots region = [ bytes | i <- [0 .. (logStoreBytes - logStoreHeaderBytes) `div` 16 - 1]
                     , Just bytes <- [bytesOf region (logStoreAddress + fromIntegral logStoreHeaderBytes + fromIntegral (16 * i)) 16] ]
      traceJson = case views' of
        [] -> object ["readable" .= False, "refusal" .= fromMaybe "no capture holds the trace header" headError]
        (_, _, first, _) : _ -> object
          [ "readable" .= True
          , "build_id" .= hex8 (headerBuildId first)
          , "build_id_matches_bank_record" .= ((== headerBuildId first) . flip word32At 16 <$> bank)
          , "init_clock" .= headerInitClock first
          , "clock" .= object ["source" .= fourcc (headerClockSource first), "hz" .= headerClockHz first, "modulus" .= headerClockModulus first]
          , "halt_records" .= [object ["address" .= hex8 a, "bytes" .= n] | (a, n) <- headerHalts first]
          , "pre_init_dropped" .= ("core 1's count is best effort: core 0's cache clean at initialisation can overwrite it" :: String)
          , "unmasked_calls" .= unmasked
          , "unmasked_note" .= (if any (> 0) unmasked
              then Just ("entry-point calls arrived where interrupt masking may not have taken (User mode); their writes can race that core's interrupt handlers, so its rings may hold torn records" :: String)
              else Nothing)
          , "rejected" .= latest rejectedCalls
          , "rejected_note" .= (if any (> 0) (latest rejectedCalls)
              then Just ("normal-operation calls were dropped for out-of-range arguments (census entries outside the published counts, counter indices past the table, record kinds outside 1..13); the trace never panics on them" :: String)
              else Nothing) ]
      latest field = [ maximum (0 : [field (st !! core) | (_, s, _, _) <- views', Just st <- [againOf (chosen s) `orElse` statusesOf (chosen s)]])
                     | core <- [0 .. coreCount - 1] ]
      unmasked = latest unmaskedCalls
      -- Per core, the status read with the most storage refusals, so its first-refusal words are set.
      storageCores =
        [ object
            [ "core" .= core, "count" .= storageUntrusted st, "first_guard_site" .= hex4 (fromIntegral (storageSite st))
            , "first_command" .= hex8 (storageCommand st), "first_detail" .= hex8 (storageDetail st), "first_clock" .= storageClock st
            , "ring_records" .= length [() | e <- allEvents, eventCore e == core, eventKind e == "storage-untrusted"]
            , "budget_hit" .= (storageUntrusted st > siteBudget) ]
        | core <- [0 .. coreCount - 1]
        , st : _ <- [reverse (sortOn storageUntrusted [all' !! core | (_, s, _, _) <- views', Just all' <- [againOf (chosen s) `orElse` statusesOf (chosen s)]])]
        , storageUntrusted st > 0 ]
      views' = [(k, s, h, bytes) | (k, s) <- numbered, Just (h, bytes) <- [headerOf (chosen s)]]
      allEvents = concatMap fst eventsAndGaps
      budgetedSites =
        [ object
            [ "site" .= hex4 site, "name" .= name, "counter" .= index
            , "cores" .= [ object [ "core" .= core, "count" .= count, "ring_records" .= rings, "budget_hit" .= (count > fromIntegral siteBudget) ]
                         | core <- [0 .. coreCount - 1]
                         , let count = sum [counterValue c | c <- counters, counterCore c == core, counterIndex c == index]
                               rings = length [() | e <- allEvents, eventCore e == core, eventSite e == site]
                         , count > 0 || rings > 0 ] ]
        | (site, index, name) <- resolutionBudgets resolution ]
      stamps = do
        control <- whole BootLogControl
        logBytes <- whole BootLog
        bootStamps control logBytes
      exceptionsIn c = parseExceptions <$> wholeIn windows c Exceptions
      marksIn c = parseMarks . B.drop (marksOffset - exceptionOffset) <$> wholeIn windows c Exceptions
      exceptionBytes = whole Exceptions
      exceptions = fromMaybe [] (exceptionsIn merged)
      marks = fromMaybe [] (marksIn merged)
      marksJson ms = [ object
          [ "stack" .= markName i, "used_bytes" .= markUsed m, "scans" .= markScans m, "clock" .= markClock m
          , "capacity_bytes" .= (if i < coreCount then Just handlerStackBytes else Nothing)
          , "painted" .= (markState m /= 0)
          , "state" .= hex8 (markState m) ]
        | (i, m) <- zip [0 ..] ms ]
      refusalCountsJson c =
        [ object ["core" .= core, "committed" .= (refusalCommitted . (!! core) <$> statusesOf c), "claimed" .= (refusalClaimed <$> counts), "dropped" .= (refusalDropped <$> counts)]
        | core <- [0 .. coreCount - 1], let counts = (!! core) <$> refusalCountsIn c ]
      -- The merged refusal area: each slot from the latest stop whose own committed count covers it,
      -- else, unconfirmed, from the latest stop that holds it.
      refusalEvents core =
        let pick i = listToMaybe (reverse [ event core "refusal" (toInteger i) True r ["capture" .= k]
                                          | (k, s) <- numbered, Just n <- [refusalCommittedIn core (chosen s)], i < n, Just r <- [refusalSlot core (chosen s) i] ])
              `orElse` listToMaybe (reverse [ event core "refusal" (toInteger i) False r ["capture" .= k, "unconfirmed" .= True]
                                            | (k, s) <- numbered, Just r <- [refusalSlot core (chosen s) i] ])
        in mapMaybe pick [0 .. refusalSlots - 1]
      refusalsByCore = [(core, refusalEvents core) | core <- [0 .. coreCount - 1]]
      refusalKey e = (eventSite e, eventKind e == "exception")
      budgetCount core site = case [index | (s, index, _) <- resolutionBudgets resolution, s == site] of
        index : _ -> Just (sum [counterValue c | c <- counters, counterCore c == core, counterIndex c == index])
        [] -> Nothing
      refusalSites =
        [ object
            [ "site" .= hex4 site, "exceptions" .= isException
            , "name" .= (if isException then Just "CPU exceptions (site 0)" else M.lookup site (resolutionSites resolution))
            , "cores" .= [ object [ "core" .= core, "records" .= held, "count" .= count, "budget_hit" .= (held >= refusalBudget) ]
                         | (core, records) <- refusalsByCore
                         , let held = length [() | e <- records, refusalKey e == (site, isException)]
                               count = if isException then exceptionCount <$> listToMaybe (drop core exceptions) else budgetCount core site
                         , held > 0 || maybe False (> 0) count ] ]
        | (site, isException) <- nub (sort ([refusalKey e | (_, records) <- refusalsByCore, e <- records]
                                            ++ [(site, False) | (site, _, _) <- resolutionBudgets resolution, core <- [0 .. coreCount - 1], maybe False (> 0) (budgetCount core site)])) ]
      refusalDroppedNow = [maybe 0 (refusalDropped . (!! core)) (refusalCountsIn merged) | core <- [0 .. coreCount - 1]]
      -- Root's live-view start refused by the lens policy: ImgDc 0x3f13 (queue 47) or LensDc 0x4202
      -- (queue 50) as PeerRefused records in the refusal area (saclac peers' `c1::refused`).
      liveViewRefusals = [ e | (_, records) <- refusalsByCore, e <- records, eventKind e == "peer-refused"
                         , let w = fst (eventWords e), ((w `shiftR` 16) .&. 0xff, w .&. 0xffff) `elem` [(47, 0x3f13), (50, 0x4202)] ]
      -- The FIFO-control guard (`fifoControlSite`): each record is RetainedEnter (site address, the
      -- contaminated local it replaced), context the task; its count is counter `fifoControlCounter`,
      -- else the records kept. The record holds neither the channel nor the caller.
      fifoFirings = nubOrdOn (\e -> (eventCore e, eventClock e, eventContext e, eventWords e))
        ([e | (_, records) <- refusalsByCore, e <- records, eventSite e == fifoControlSite] ++ [e | e <- allEvents, eventSite e == fifoControlSite])
      fifoCores = [(core, sum [toInteger (counterValue c) | c <- counters, counterCore c == core, counterIndex c == fifoControlCounter]) | core <- [0 .. coreCount - 1]]
      fifoKept = toInteger (length [() | (_, records) <- refusalsByCore, e <- records, eventSite e == fifoControlSite])
      fifoCount = max (sum (map snd fifoCores)) fifoKept
      fifoTask e = if eventContext e >= 1 && eventContext e < 0x80 then "task " ++ show (eventContext e) else "context 0x" ++ showHex (eventContext e) ""
      fifoFiringText e = fifoTask e ++ " value " ++ hex8 (snd (eventWords e))
        ++ maybe "" (\(channel, channelBase) -> " (residue looks like channel " ++ show channel ++ " base " ++ hex8 channelBase ++ ", inferred)") (residueChannel (snd (eventWords e)))
      fifoShown = take 4 (nubOrdOn (\e -> (eventContext e, snd (eventWords e))) fifoFirings)
      fifoLine = "FIFO-control guard fired " ++ show fifoCount ++ " time(s), each storing stock's clean value; expected on a body session: many firings"
        ++ " (emulator: about 1 per 7,200 stores; the panel link stores continuously); the ring keeps the first " ++ show siteBudget
        ++ " records per core, the count continues; channel and caller not recorded"
        ++ (if null fifoShown then "" else "; " ++ intercalate ", " (map fifoFiringText fifoShown) ++ (if length fifoShown < length fifoFirings then ", ..." else ""))
        ++ ": stock's interrupt window on the body"
      fifoJson = object
        [ "site" .= hex4 fifoControlSite, "counter" .= fifoControlCounter, "count" .= fifoCount
        , "cores" .= [object ["core" .= core, "count" .= n] | (core, n) <- fifoCores, n > 0]
        , "firings" .= [ object
            [ "core" .= eventCore e, "clock" .= eventClock e, "ring" .= eventRing e, "context" .= eventContext e
            , "task" .= (if eventContext e >= 1 && eventContext e < 0x80 then Just (eventContext e) else Nothing)
            , "value" .= hex8 (snd (eventWords e)), "channel" .= ("not recorded" :: String), "caller" .= ("not recorded" :: String)
            , "residue_channel_inferred" .= fmap (\(channel, channelBase) -> object ["channel" .= channel, "base" .= hex8 channelBase]) (residueChannel (snd (eventWords e))) ]
          | e <- fifoFirings ]
        , "ring_budget" .= siteBudget
        , "meaning" .= ("the FIFO-control guard (persistence_guard, over driver_write_output_word_1c at 0x64c5e0) replaced a contaminated local, so the store kept stock's clean value: stock's interrupt window on the body. The shared writer runs on every serial channel, so any count is clean (never UNEXPECTED); a body session is expected to fire it many times (emulator: about 1 per 7,200 stores; the panel link stores continuously). Its budgeted site keeps the first ring_budget records per core per boot in the rings (and the first 4 in the refusal area) while counter 435 keeps counting. Firings are the records kept: task from the record's context and the contaminated value; the record holds neither the channel nor the caller. residue_channel_inferred: the value less 0x3311 equals a serial channel base (0xfff84000 + 0x40 x channel, replacement/power_lifecycle serial_driver.rs, lens_transport wire.rs), i.e. the interrupted register was likely that base; an inference, not recorded" :: String) ]
      core0Milestones = [milestones (st !! 0) | (_, s) <- numbered, st <- catMaybes [statusesOf (chosen s), againOf (chosen s)]]
      core0FirstIdle = testBit (foldr (.|.) 0 core0Milestones) 4
      lensSeen = not (null liveViewRefusals)
      refusalClock = minimum (map eventClock liveViewRefusals)
      lensSeenText
        | core0FirstIdle = "C1 saw a lens after start-up: it refused a live-view start at clock " ++ show refusalClock ++ ", live view stopped; a dark shooting screen is expected; the session ends by battery removal after one read."
        | otherwise = "C1 saw a lens: it refused the live-view start, live view never started and Root never reached first idle; a dark shooting screen is expected; the session ends by battery removal after one read."
      -- Lens communication and C1's lens guard (`lensLinkSite`): the guard refuses lens
      -- communication's state-1 action for a received 0x7200, the only way into state 2 (link
      -- open), so state 1 holds. Each refusal is RetainedEnter (0x6b8f78, 0x6b9c30) then
      -- PersistRefused (operation 4, bank 7, offset = the sender's callback, length = the sender's
      -- task); its machine's history ring shows (1, 2) then (1, 5). On a no-lens body neither a
      -- refusal nor a state-2 reading is expected: both are UNEXPECTED.
      lensComIn c = (\b -> [word32At b (4 * i) | i <- [0 .. B.length b `div` 4 - 1]]) <$> wholeIn windows c (LensCom "state")
      lensComStops = [(k, s, lensComIn (chosen s), flip word32At 0 <$> wholeIn windows (chosen s) (LensCom "message")) | (k, s) <- numbered]
      lensComOpen = [(k, s, ws) | (k, s, Just ws, _) <- lensComStops, 2 `elem` ws]
      lensLinkRefusals = [e | (_, records) <- refusalsByCore, e <- records, eventSite e == lensLinkSite, eventKind e == "persist-refused"]
      lensLinkCount = max (toInteger (length lensLinkRefusals)) (sum [toInteger n | core <- [0 .. coreCount - 1], Just n <- [budgetCount core lensLinkSite]])
      -- Callback 0 is an update flow (no callback): USB-update machine 2's rows 13/106/143, or the
      -- firmware-update screen's write start, application machine 46 (modal 0x2e) action 2, which
      -- posts syscont 0x0603; task 43 with callback 0 is only the -c1-lens-link-forced control.
      lensLinkSender e = let (a, callback) = eventWords e in
        "sender task " ++ show (a .&. 0xfffff) ++ ", callback " ++ hex8 callback
          ++ (if callback == 0x006c4a84 then " (lens watch 0x6c31f0)"
              else if callback == 0 && a .&. 0xfffff == 43 then " (Root's task: the -c1-lens-link-forced control's post)"
              else if callback == 0 then " (an update flow, no callback: a USB-update row, or the firmware-update screen's write start, UI machine 46 through syscont 0x0603)"
              else "")
      lensLinkLine = "UNEXPECTED: lens link 0x7200 refused " ++ show lensLinkCount ++ " time(s) at lens communication ("
        ++ intercalate "; " (map lensLinkSender (take 4 lensLinkRefusals)) ++ "): the guard kept state 1, so the link never opened; on a no-lens body no 0x7200 is expected"
      lensComAlert (k, s, ws) = "UNEXPECTED at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): lens communication state words " ++ intercalate "/" (map show ws)
        ++ " hold 2 (link open), which C1's lens guard should make impossible"
      -- The UI's startup mode (+0xbb6c, the two before it, pending +0xbb78): 8 is the firmware-update
      -- screen (power-on input 9 held), the only way to UI machine 46's 0x7200 producer.
      startupModeStops = [ (k, s, (mode, word32At b 0, word32At b 4, word32At b 8))
                         | (k, s) <- numbered, Just b <- [wholeIn windows (chosen s) (LensCom "startup-mode")]
                         , Just mode <- [flip word32At 0 <$> wholeIn windows (chosen s) (AutoPowerOff "0x9500ec")] ]
      startupUpdate = [stop | stop@(_, _, (mode, _, _, pending)) <- startupModeStops, mode == 8 || pending == 8]
      startupAlert (k, s, (mode, p1, p2, pending)) = "STOP NOW at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): UI startup mode " ++ intercalate "/" (map show [mode, p1, p2, pending])
        ++ " holds 8, the firmware-update screen; the session must hold no key at power-on"
      lensComUnexpected = lensLinkCount > 0 || not (null lensComOpen) || not (null startupUpdate)
      lensComJson = object
        [ "stops" .= [ object ["stop" .= k, "directory" .= sourceDirectory s, "states" .= ws, "last_message" .= fmap hex8 m] | (k, s, ws, m) <- lensComStops ]
        , "transfer_queue" .= (wordsOf <$> whole (LensCom "transfer"))
        , "link_open_stops" .= [k | (k, _, _) <- lensComOpen]
        , "guard_site" .= hex4 lensLinkSite, "guard_refusals" .= lensLinkCount
        , "refusals" .= [object ["core" .= eventCore e, "clock" .= eventClock e, "sender_task" .= (fst (eventWords e) .&. 0xfffff), "callback" .= hex8 (snd (eventWords e))] | e <- lensLinkRefusals]
        , "startup_mode" .= [object ["stop" .= k, "directory" .= sourceDirectory s, "mode" .= mode, "previous" .= [p1, p2], "pending" .= pending] | (k, s, (mode, p1, p2, pending)) <- startupModeStops]
        , "update_screen_stops" .= [k | (k, _, _) <- startupUpdate]
        , "meaning" .= ("lens communication (queue 98) at each stop: state, previous states (1 local answers, 2 link open), the last message header (opcode | sender << 16 | queue << 24) and the link transfer queue (head, tail, count). C1's lens guard (site 0x0398) refuses state 1's action for 0x7200, the only way into state 2, returning event 5 so state 1 holds; its history ring 0x957a1c shows (1, 2) then (1, 5) per refusal, not an 0x7251. A refusal or a state-2 word is UNEXPECTED on a no-lens body. startup_mode: the UI's startup mode words 0x9500ec (mode, two previous, pending); 8 is the firmware-update screen, a STOP NOW (the binding image's runs read 3/4/3/0 after playback, 3/1/0/0 without)" :: String) ]
      imageBase = either (const Nothing) (Just . subtract 32 . F.symbolAddress) (F.lookupSymbol symbols "__fixed_body_start")
      breakIn c = flip word32At 0 <$> wholeIn windows c HeapBreak
      marginOf b = (\top -> toInteger top - toInteger b) <$> imageBase
      -- Task 1's stack low end, read at every stop; the stack grows down, so its lowest words are
      -- the last a deepening stack reaches. With the fill (task 1's id pattern, `task1StackFill`)
      -- still in the first stop's lowest word, every word off the fill is a touch, at that stop too.
      -- Without it there (or with no fill configured) the fill is absent: reported, never a touch,
      -- and that stop is the baseline: a word changed at a later stop is a touch.
      stackWords bytes = [word32At bytes (4 * i) | i <- [0 .. B.length bytes `div` 4 - 1]]
      stackReads = [(k, s, stackWords <$> wholeIn windows (chosen s) Task1StackLow) | (k, s) <- numbered]
      stackBaseline = listToMaybe [(k, ws) | (k, _, Just ws) <- stackReads]
      (stackForm, stackFill) = case (stackBaseline, task1StackFill) of
        (Just (_, w : _), Just f) | w == f -> (Just ("fill" :: String), Just f)
        (Just _, _) -> (Just "baseline", Nothing)
        _ -> (Nothing, Nothing)
      stackFillAbsent = isJust task1StackFill && stackForm == Just "baseline"
      stackAddress i = task1StackLowAddress + 4 * fromIntegral i
      stackTouches = [ (k, s, changed)
                     | (k, s, Just ws) <- stackReads
                     , let changed = case (stackFill, stackBaseline) of
                             (Just f, _) -> [i | (i, w) <- zip [0 :: Int ..] ws, w /= f]
                             (Nothing, Just (k0, first)) | k0 /= k -> [i | (i, w, o) <- zip3 [0 :: Int ..] ws first, w /= o]
                             _ -> [] ]
      stackTouched = [(k, s, changed) | (k, s, changed@(_ : _)) <- stackTouches]
      stackRange = "[" ++ hex8 task1StackLowAddress ++ ", " ++ hex8 (task1StackLowAddress + fromIntegral task1StackLowBytes) ++ ")"
      stackAlert (k, s, changed) =
        "UNEXPECTED at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): task 1's stack low end " ++ stackRange ++ " touched over ["
          ++ hex8 (stackAddress (minimum changed)) ++ ", " ++ hex8 (stackAddress (maximum changed + 1)) ++ "), lowest touched address " ++ hex8 (stackAddress (minimum changed))
          ++ ", " ++ show (length changed) ++ " word(s) " ++ maybe "changed since the first stop" (\f -> "differ from the fill " ++ hex8 f) stackFill
          ++ "; full plan once, then battery removal"
      stackJson = object
        [ "range" .= stackRange, "bytes" .= task1StackLowBytes
        , "form" .= stackForm, "expected_fill" .= (hex8 <$> task1StackFill)
        , "fill_word" .= (hex8 <$> stackFill), "baseline_stop" .= (if isJust stackFill then Nothing else fst <$> stackBaseline)
        , "fill_absent" .= stackFillAbsent
        , "first_stop_lowest_word" .= (hex8 <$> (stackBaseline >>= listToMaybe . snd))
        , "note" .= (if stackFillAbsent
            then Just ("fill absent: the first stop's lowest word is not " ++ maybe "" hex8 task1StackFill ++ ", so the first stop is the baseline and only later changes are touches; a missing fill is not an overflow and ends nothing" :: String)
            else Nothing)
        , "touched" .= not (null stackTouched)
        , "stops" .= [ object
            [ "stop" .= k, "directory" .= sourceDirectory s, "read" .= isJust ws
            , "lowest_touched" .= (lookup k [(k', hex8 (stackAddress (minimum c))) | (k', _, c) <- stackTouched])
            , "touched_words" .= (lookup k [(k', length c) | (k', _, c) <- stackTouches]) ]
          | (k, s, ws) <- stackReads ]
        , "meaning" .= ("the low 1,024 B of task 1's stack [0xa4b200, 0xa4be00), kept for stock callees, read at every stop; the stack grows down. form fill: the first stop's lowest word holds task 1's id pattern 0x01010101 (patterned before task creation), and every word off it is a touch at every stop; form baseline: the fill is absent (fill_absent, reported, never a touch), the first stop is the baseline and a word changed after it is a touch. A touch is UNEXPECTED (below lies task 0x50's stack, whose top frames are live): full plan once, then battery removal" :: String) ]
      stopJson ((k, s), previous) =
        let c = chosen s
            deltas = case previous of
              Nothing -> []
              Just p -> [ object ["core" .= core, "index" .= index, "name" .= counterLabel named, "previous" .= old, "value" .= new, "delta" .= (toInteger new - toInteger old)]
                        | core <- [0 .. coreCount - 1], index <- [0 .. counterCapacity - 1]
                        , Just new <- [counterRead c core index], Just old <- [counterRead (chosen p) core index], new /= old
                        , let named = counterNamed core index new ]
            strobeState = (.&. 0xffff) . flip word32At 0 <$> wholeIn windows c StrobeState
        in object
          [ "stop" .= k, "directory" .= sourceDirectory s, "resume_from" .= matchResumeFrom (sourceMatch s)
          , "readable" .= isJust (headerOf c)
          , "status" .= fmap (map statusJson) (statusesOf c)
          , "status_again" .= fmap (map statusJson) (againOf c)
          , "panic" .= maybe [] (\(_, bytes) -> [panicJson resolution p | p <- parsePanics (B.take (coreCount * panicStride) (B.drop panicOffset bytes)), panicMagicWord p == panicMagic]) (headerOf c)
          , "counters" .= countersIn c
          , "counter_deltas" .= deltas
          , "exceptions" .= fmap (zipWith (exceptionJson resolution) [0 ..]) (exceptionsIn c)
          , "stack_marks" .= fmap marksJson (marksIn c)
          , "refusals" .= refusalCountsJson c
          , "strobe_state" .= strobeState
          , "charge_label" .= (strobeState >>= chargeLabel)
          , "read_clock_ns" .= (if M.null (captureTicks c) then Nothing else Just (minimum (M.elems (captureTicks c))))
          , "counters_clock_ns" .= listToMaybe (sort [t | w <- windows, isCounters (windowRole w), Just t <- [M.lookup (windowIndex w) (captureTicks c)]])
          , "emulated_clock" .= captureEmulatedClock c ]
      isCounters role = case role of Counters _ -> True; _ -> False
      -- Each handler core's mark against the tiers, at the first stop whose read shows it in one
      -- (a mark never comes down, so a rise between stops is no event): core 0 above
      -- `handlerPredictedBytes` (its priority-10 handler on the scanout chain at level 2) and up to
      -- `handlerAlertBytes` a third level joined, reported, not a stop; any core above
      -- `handlerAlertBytes` UNEXPECTED (deeper than any run; for core 0 inside the analysed bound):
      -- finish the read, full plan once, then end the session; the area's size `handlerStackBytes`
      -- (a nest reached the bottom of the painted area, the only overrun signal) stops it now.
      handlerTier core used
        | used >= handlerStackBytes = Just HandlerFullArea
        | used > handlerAlertBytes = Just HandlerUnexpected
        | core == 0 && used > handlerPredictedBytes = Just HandlerThirdLevel
        | otherwise = Nothing
      handlerMarks = M.toList (M.fromListWith (\_ earlier -> earlier)
        [ ((core, tier), (k, s, used))
        | (k, s) <- numbered, Just ms <- [marksIn (chosen s)], (core, m) <- zip [0 :: Int ..] (take coreCount ms)
        , let used = fromIntegral (markUsed m) :: Int, Just tier <- [handlerTier core used] ])
      handlerStopNow = or [tier == HandlerFullArea | ((_, tier), _) <- handlerMarks]
      handlerUnexpected = or [tier /= HandlerThirdLevel | ((_, tier), _) <- handlerMarks]
      handlerAlert ((core, tier), (k, s, used)) = case tier of
        HandlerFullArea -> "HANDLER STACK at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): core " ++ show core ++ "'s handler mark " ++ show used
          ++ " B is the whole " ++ show handlerStackBytes ++ " B area [0x70001000, 0x70002000): a nest reached its bottom; stop the session now (battery removal)"
        HandlerUnexpected -> "UNEXPECTED at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): core " ++ show core ++ "'s handler mark " ++ show used
          ++ " B, above " ++ show handlerAlertBytes ++ " B and below the " ++ show handlerStackBytes ++ " B area: deeper than any run"
          ++ (if core == 0 then ", inside the analysed bound" else "") ++ "; finish the read, full plan once, then end the session"
        HandlerThirdLevel -> "HANDLER STACK at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): core 0's handler mark " ++ show used
          ++ " B, above the predicted " ++ show handlerPredictedBytes ++ " B and up to " ++ show handlerAlertBytes ++ " B: a third level joined (reported, not a stop)"
      -- Core 0's handler line: its latest mark's reading.
      core0Reading = listToMaybe marks <&> \m ->
        let used = fromIntegral (markUsed m) :: Int
            (reading, text) = case handlerTier (0 :: Int) used of
              Just HandlerFullArea -> ("full-area" :: String, "the whole " ++ show handlerStackBytes ++ " B area: a nest reached its bottom; stop the session now")
              Just HandlerUnexpected -> ("unexpected", "UNEXPECTED, above " ++ show handlerAlertBytes ++ " B: deeper than any run, inside the analysed bound; finish the read, full plan once, then end the session")
              Just HandlerThirdLevel -> ("third-level", "above the predicted " ++ show handlerPredictedBytes ++ " B: a third level joined (reported, not a stop)")
              Nothing -> ("predicted", "predicted, up to " ++ show handlerPredictedBytes ++ " B: the priority-10 handler on the scanout chain at level 2")
        in (used, reading, "handler: core 0 mark " ++ show used ++ " B, " ++ text)
      rest =
        [ "storage_untrusted" .= object
            [ "set" .= not (null storageCores), "cores" .= storageCores
            , "meaning" .= ("a NAND command issuer refused a program or erase the request layer did not stop; storage is not trusted and the session ended" :: String) ]
        , "alerts" .= (terminalAlerts ++ [fifoLine | fifoCount > 0] ++ [ "STORAGE UNTRUSTED on core " ++ show core ++ ": NAND issuer refusal(s), the session ended" | (core, n) <- zip [0 :: Int ..] (latest storageUntrusted), n > 0 ]
            ++ map handlerAlert handlerMarks
            ++ [ "REFUSAL AREA FULL on core " ++ show core ++ ": " ++ show n ++ " refusal record(s) of sites within their budget were not kept"
               | (core, n) <- zip [0 :: Int ..] refusalDroppedNow, n > 0 ]
            ++ [lensSeenText | lensSeen]
            ++ [lensLinkLine | lensLinkCount > 0]
            ++ map lensComAlert lensComOpen
            ++ map startupAlert startupUpdate
            ++ map stackAlert stackTouched
            ++ [ "WARNING at stop " ++ show k ++ " (" ++ sourceDirectory s ++ "): 30 s auto power-off override ARMED" | (k, s, Just (_, _, _, True)) <- powerOffStops ]
            ++ [ "PANIC on core " ++ show (panicCore p) ++ ": first at pc " ++ hex8 (panicPc p) ++ " (the cause), " ++ show (max 1 (panicCount p) - 1) ++ " later panic(s)"
               | p <- panicRecords ]
            ++ [ "UNIT HALT: entry " ++ withName unitEntryName entry ++ " class " ++ withName haltClassName cls ++ " (the cause)" ++ maybe "" (\n -> ", " ++ show n ++ " later halt(s)") later
               | Just (True, later, _) <- [unitHalt], Just b <- [whole (HaltRecord "rb_unit_halt_record")], let entry = word32At b 4; cls = word32At b 8 ])
        , "panics" .= object
            [ "cores" .= panicsJson
            , "meaning" .= ("each core's first panic (the cause, kept: later panics leave the record as it is) and the count of every panic; later_panics followed it, the first 8 of them also as panic ring records" :: String) ]
        , "unit_halt" .= fmap (\(_, _, v) -> v) unitHalt
        , "terminal_events" .= terminalJson
        , "fifo_control" .= fifoJson
        , "auto_power_off" .= powerOffJson
        , "live_view" .= liveJson
        , "terminal" .= (if isNothing terminalWord && isNothing terminalMark then Nothing else Just (object
            [ "word" .= (hex8 <$> terminalWord)
            , "cores" .= [ object
                [ "core" .= core, "terminal" .= ((/= 0) . (`lane` core) <$> terminalWord), "lane" .= ((`lane` core) <$> terminalWord)
                , "mark_task_record" .= (hex8 . (!! core) <$> terminalMark) ]
              | core <- [0 .. coreCount - 1] ]
            , "terminal_cores" .= [core | Just t <- [terminalWord], core <- [0 .. coreCount - 1], lane t core /= 0]
            , "meaning" .= ("rb_unit_terminal: one byte lane per core (byte 0 core 0, byte 1 core 1), nonzero once that core entered the unit halt or panic path (the halt or panic record says which); rb_unit_terminal_mark: per core the running task's record pointer (kernel word 0x40054760 core 0, 0x400e4720 core 1) of the last task that entered it, bit 0 set when that entry was a panic, never cleared, 0 = none" :: String) ]))
        , "task1_stack_low" .= stackJson
        , "lens_communication" .= lensComJson
        , "lens_seen" .= object
            [ "set" .= lensSeen, "live_view_refusals" .= liveViewRefusals
            , "first_refusal_clock" .= (if lensSeen then Just refusalClock else Nothing)
            , "core0_first_idle" .= (if null core0Milestones then Nothing else Just core0FirstIdle)
            , "message" .= (if lensSeen then Just lensSeenText else Nothing)
            , "meaning" .= ("set when the refusal area holds the lens policy's refusal of a live-view start (ImgDc 0x3f13 on queue 47 or LensDc 0x4202 on queue 50); the message says whether core 0 had reached first idle (a lens seen after start-up) or not (live view never started)" :: String) ]
        , "stack_marks" .= object
            [ "read" .= isJust exceptionBytes
            , "stacks" .= marksJson marks
            , "handler_predicted_bytes" .= handlerPredictedBytes
            , "handler_unexpected_above_bytes" .= handlerAlertBytes
            , "handler_stop_at_bytes" .= handlerStackBytes
            , "core0_reading" .= fmap (\(used, reading, line) -> object ["used_bytes" .= used, "reading" .= reading, "line" .= line]) core0Reading
            , "meaning" .= ("the deepest use seen of each painted stack, in bytes below its top, as of its last scan (milestones, panic and exception records); a mark never comes down. A handler stack is painted [0x70001000, 0x70001ffc) with 0xd5d5d5d5 from task context, below its saved-SP word, so an untouched one reads 4 and one whose bottom word a nest overwrote reads the whole 4096; state is the handler's painted bytes or the stack's base, 0 before either. core0_reading: up to handler_predicted_bytes predicted (the priority-10 handler on the scanout chain at level 2); above it and up to handler_unexpected_above_bytes a third level joined (reported, not a stop); above that UNEXPECTED, deeper than any run, inside the analysed bound (finish the read, full plan once, then end the session; core 1 likewise); a mark of handler_stop_at_bytes (the whole area: the only overrun signal, either core) stops the session now" :: String) ]
        , "exceptions" .= object
            [ "read" .= isJust exceptionBytes
            , "cores" .= [exceptionJson resolution core e | (core, e) <- zip [0 :: Int ..] exceptions]
            , "meaning" .= ("each core's first CPU exception that reached stock's dispatcher 0x40cac/0xd0cac, after the overlay loader's paging and the lazy VFP switch, which never reach it; count is every one, and stock then resumes, reports or spins as it would have" :: String) ]
        , "refusals" .= object
            [ "read" .= isJust (whole Refusals)
            , "slots" .= refusalSlots, "budget" .= refusalBudget
            , "cores" .= [ object
                [ "core" .= core, "committed" .= (latest refusalCommitted !! core)
                , "claimed" .= (refusalClaimed . (!! core) <$> refusalCountsIn merged), "dropped" .= (refusalDropped . (!! core) <$> refusalCountsIn merged)
                , "records" .= records ]
              | (core, records) <- refusalsByCore ]
            , "sites" .= refusalSites
            , "meaning" .= ("per core, the first 4 records of each refusal site (budgeted sites, storage untrusted, CPU exceptions, halts, heap refusals, peer refusals, persist refusals, completion timeouts) per boot, kept apart from the rings so routine records never crowd them out; the same records are in the rings too. count is every call where a counter exists (budgeted sites, exceptions); budget_hit: the site holds its 4, so later ones are not kept here; dropped: records of sites within their budget that found the 48 slots full" :: String) ]
        , "stops" .= map stopJson (zip numbered (Nothing : map Just (map snd numbered)))
        , "budgeted_sites" .= budgetedSites
        , "site_budget" .= siteBudget
        , "trace_symbol" .= hex8 base
        , "pass" .= pass
        , "captures" .= [ object
            [ "capture" .= k, "directory" .= sourceDirectory s, "resume_from" .= matchResumeFrom (sourceMatch s)
            , "plan_windows" .= length (matchGiven (sourceMatch s)), "passes" .= M.keys (sourcePasses s)
            , "journal" .= captureJournal (chosen s), "notes" .= captureNotes (chosen s), "captured" .= M.size (captureWindows (chosen s)) ]
            | (k, s) <- numbered ]
        , "same_boot" .= sameBoot
        , "ordering" .= ("records of one core are in write order; across cores only the clock orders them, to one tick of its source" :: String)
        , "preloaded_flag" .= flag
        , "route" .= route
        , "lens" .= object
            [ "words" .= object [K.fromString name .= fmap wordsOf bytes | (name, bytes) <- lens]
            , "bf54" .= lensWord "bf54", "bf88" .= lensWord "bf88"
            , "ui_flag_0x38" .= ((\w -> w .&. 0x01000000 /= 0) <$> lensWord "ui-flags")
            , "driver_attach_word" .= (lookup "lens-driver" lens >>= fmap (`word32At` 4))
            , "detect_debounced" .= (lookup "detect-input" lens >>= fmap (`B.index` 1))
            , "detect_latest_sample" .= (lookup "detect-input" lens >>= fmap (`B.index` 2))
            , "presence_signal" .= ("detect_debounced (+0x15) only; detect_latest_sample (+0x16) is not a presence signal: on the default emulator route it returns to 0 after detection while +0x15 stays 1" :: String) ]
        , "bank_record" .= (bank >>= \b -> let w i = word32At b (4 * i) in Just (object
            [ "magic_ok" .= (w 0 == FL.recordMagic), "load_address" .= hex8 (w 1), "bytes" .= w 2
            , "crc32" .= hex8 (w 3), "build_id" .= hex8 (w 4), "bss" .= [hex8 (w 5), hex8 (w 6)] ]))
        , "heap_break" .= (hex8 . flip word32At 0 <$> whole HeapBreak)
        , "heap" .= object
            [ "image_base" .= (hex8 <$> imageBase), "break" .= (hex8 <$> breakIn merged), "margin" .= (breakIn merged >>= marginOf)
            , "stops" .= [ object ["stop" .= k, "directory" .= sourceDirectory s, "break" .= (hex8 <$> b), "margin" .= (b >>= marginOf)]
                         | (k, s) <- numbered, let b = breakIn (chosen s) ]
            , "meaning" .= ("the general heap's break word 0x00829a08 (runtime_extend_heap_break, xm1_saclac_heap_extend) at each stop and merged (latest); margin = image base (__fixed_body_start - 32, the fixed image's load address and the heap's ceiling) - break" :: String) ]
        , "halt_records" .= mapMaybe (haltWords . fst) (optionalHaltSymbols ++ haltSymbols)
        , "trace" .= traceJson
        , "boot_log" .= object
            [ "route" .= route
            , "writer" .= (if route == "sd" then Just ("stock boot record 1 (boot-40048), patched: logger 0x40b0, buffer cell 0x400042e4" :: String) else Nothing)
            , "control" .= (wordsOf <$> whole BootLogControl)
            , "words" .= (wordsOf <$> whole BootLog)
            , "stamps" .= stamps
            , "stages" .= (stageJson <$> (bootStages <$> stamps))
            , "steps" .= (stepJson <$> (bootSteps <$> stamps))
            , "counter" .= ("counter word 0xfff91000 as the logger read it (boot-40048 0x40f0..0x40f4); its rate is not established, so intervals are raw counts modulo 2^32" :: String) ]
        , "log_store" .= (logHeader >>= \h -> Just (object
            [ "text" .= C.unpack (C.takeWhile (/= '\0') (B.take 0x1c h)), "capacity" .= word16At h 0x1c, "next_index" .= word16At h 0x1e
            , "tick" .= (flip word32At 0 <$> whole Tick)
            , "slots_read" .= length (slots (captured LogSlots))
            , "nonzero_slots" .= length (filter (B.any (/= 0)) (slots (captured LogSlots))) ]))
        ]
  let imageBytes address size = image >>= \img ->
        let at = fromIntegral address in if at + size <= B.length img then Just (B.take size (B.drop at img)) else Nothing
      capturedTables = captured DispatchTables ++ captured ModalTables
      capturedWord address = flip word32At 0 <$> bytesOf capturedTables address 4
      tableWord address = case image of
        Just _ -> flip word32At 0 <$> imageBytes address 4
        Nothing -> capturedWord address
      tableChecks =
        [ (address, imageWord, word32At bytes offset)
        | (start, bytes) <- capturedTables, offset <- [0, 4 .. B.length bytes - 4]
        , let address = start + fromIntegral offset
        , Just imageWord <- [flip word32At 0 <$> imageBytes address 4] ]
      bankAddress = listToMaybe [windowAddress w | w <- windows, windowRole w == BankRecord]
      imageJson = case image of
        Nothing -> object ["given" .= False, "census_words_from" .= ("captured tables, when the full plan read them" :: String)]
        Just img -> object
          [ "given" .= True, "bytes" .= B.length img, "census_words_from" .= ("image" :: String)
          , "bank_record_matches" .= ((\b a -> Just b == imageBytes a (B.length b)) <$> bank <*> bankAddress)
          , "table_words_checked" .= length tableChecks
          , "table_differences" .= [object ["address" .= hex8 a, "image" .= hex8 i, "captured" .= hex8 c] | (a, i, c) <- tableChecks, i /= c] ]
      census = whole Census <&> \bytes ->
        [ CensusEntry core entry set table index tableBase address word (word >>= \w -> (\(_, _, name) -> name) <$> functionAt resolution (w .&. complement 1))
        | core <- [0 .. coreCount - 1], entry <- [0 .. censusBits - 1]
        , testBit (word32At bytes (4 * (core * censusWords + entry `div` 32))) (entry `mod` 32)
        , let (set, table, index, bases) = censusSlot entry
              tableBase = tableWord (bases + 4 * fromIntegral table)
              address = (+ 4 * fromIntegral index) <$> tableBase
              word = address >>= tableWord ]
  pure (Decoded (concatMap fst eventsAndGaps) counters (mapMaybe snd eventsAndGaps) census missing (M.map fst windowSource) (map (sourceDirectory . snd) numbered)
    (not (null stackTouched) || handlerUnexpected || lensComUnexpected) (handlerStopNow || not (null startupUpdate)) ((\(_, _, line) -> line) <$> core0Reading)
    terminalAlerts liveLines (rest ++ ["image" .= imageJson]))
  where
    orElse (Just x) _ = Just x
    orElse Nothing y = y

-- | Modal controllers 0 and 74 run in reaction to the read itself: about one task-37 notification
-- per 4 read-ram requests makes task 1 dispatch controller 0's action 97 (ui_m0_action_97), which
-- dispatches controller 74 twice; the same in stock, base and C1.
censusDuringReads :: CensusEntry -> Bool
censusDuringReads c = censusSet c == "modal-action" && censusTable c `elem` [0, 74]

censusReadNote :: String
censusReadNote = "modal controllers 0 and 74 are expected at every stop with a read: stock's own reaction to USB read traffic (about one task-37 notification per 4 read requests makes task 1 dispatch controller 0's action 97, ui_m0_action_97, which dispatches controller 74 twice), the same in stock, base and C1; expected_during_reads marks them"

-- | A census bit's set, table (saclac machine or modal controller), index in that table and the
-- base-pointer array naming the table.
censusSlot :: Int -> (String, Int, Int, Word32)
censusSlot entry
  | entry < censusSecondBase = let (table, index) = locate entry 0 saclacActionCounts in ("saclac-action", table, index, actionTableBases)
  | entry < censusModalBase = let k = entry - censusSecondBase in ("saclac-second", k `div` 2, k `mod` 2, secondTableBases)
  | otherwise = let (table, index) = locate (entry - censusModalBase) 0 (map snd modalActionTables) in ("modal-action", table, index, modalActionPointers)
  where
    locate e m (c : cs) | e >= c = locate (e - c) (m + 1) cs
    locate e m _ = (m, e)

-- | One census bit that was set: the stock table entry an owned dispatcher entered on `core`, its
-- table base and entry address as read from RAM, the entry's stock word and its function. `set` is
-- saclac-action, saclac-second or modal-action; `table` the saclac machine or modal controller.
data CensusEntry = CensusEntry
  { censusCore, censusEntry :: Int, censusSet :: String, censusTable, censusIndex :: Int
  , censusBase, censusAddress, censusWord :: Maybe Word32, censusFunction :: Maybe String }

instance ToJSON CensusEntry where
  toJSON c = object
    [ "core" .= censusCore c, "entry" .= censusEntry c, "set" .= censusSet c, "table" .= censusTable c, "index" .= censusIndex c
    , "table_base" .= (hex8 <$> censusBase c), "entry_address" .= (hex8 <$> censusAddress c), "word" .= (hex8 <$> censusWord c)
    , "function" .= censusFunction c ]

instance FromJSON CensusEntry where
  parseJSON = withObject "census entry" $ \o -> do
    let hexOf name = o .:? name >>= traverse (\text -> maybe (fail ("not a hex word: " ++ text)) (pure . fromIntegral) (hexNumber text))
    CensusEntry <$> o .: "core" <*> o .: "entry" <*> o .: "set" <*> o .: "table" <*> o .: "index"
      <*> hexOf "table_base" <*> hexOf "entry_address" <*> hexOf "word" <*> o .:? "function"

fourcc :: Word32 -> String
fourcc value = [toEnum (fromIntegral ((value `shiftR` (8 * i)) .&. 0xff)) | i <- [0 .. 3]]

statusJson :: Status -> Value
statusJson s = object
  [ "keep_claimed" .= keepClaimed s, "keep_committed" .= keepCommitted s, "keep_dropped" .= keepDropped s
  , "wrap_written" .= wrapWritten s, "wrap_active" .= wrapActive s, "milestones" .= hex8 (milestones s)
  , "panics" .= panics s, "pre_init_dropped" .= preInitDropped s, "unmasked_calls" .= unmaskedCalls s, "rejected" .= rejectedCalls s
  , "storage_untrusted" .= storageUntrusted s, "storage_site" .= hex4 (fromIntegral (storageSite s)), "storage_command" .= hex8 (storageCommand s)
  , "storage_detail" .= hex8 (storageDetail s), "storage_clock" .= storageClock s, "refusal_committed" .= refusalCommitted s ]

-- | One boot-log entry of stock boot record 1's logger `0x40b0` (boot-40048): the counter at
-- `0xfff91000` and the caller's code, stored at `buffer[index]` and `buffer[index + 1]` with the
-- marker `DETS` after them, the index advancing by 2. A zero selector uses the first index (cell
-- `0x400042e8`, initial 0, at most 15), any other the second (`0x400042ec`, initial 16, at most 31).
data BootStamp = BootStamp { stampHalf :: Int, stampPosition :: Int, stampCode :: Word32, stampCounter :: Word32 }
  deriving (Eq, Show)

instance ToJSON BootStamp where
  toJSON s = object
    [ "half" .= stampHalf s, "position" .= stampPosition s, "code" .= hex8 (stampCode s), "code_value" .= stampCode s
    , "site" .= bootStampSite (stampCode s), "counter" .= stampCounter s ]

instance FromJSON BootStamp where
  parseJSON = withObject "boot stamp" $ \o -> BootStamp <$> o .: "half" <*> o .: "position" <*> o .: "code_value" <*> o .: "counter"

-- | The record's six logger calls and the codes they pass (boot-40048 bytes).
bootStampSite :: Word32 -> Maybe String
bootStampSite value = lookup value
  [ (0x01000000, "0x1e7c"), (0x11000000, "0x1fbc"), (0x01000100, "0x1f30"), (0x11000100, "0x1f48")
  , (0x01000200, "0x1d40"), (0x11000200, "0x1d70") ]

-- | The entries the logger wrote, from its control cells (buffer, first index, second index) and
-- the buffer; Nothing unless the buffer cell names the boot log.
bootStamps :: B.ByteString -> B.ByteString -> Maybe [BootStamp]
bootStamps control logBytes
  | B.length control < 12 || word32At control 0 /= bootLogAddress = Nothing
  | otherwise = Just (half 0 0 15 ++ half 1 16 31)
  where
    words' = B.length logBytes `div` 4
    half h start limit =
      let end = min (fromIntegral (word32At control (4 + 4 * h))) (limit + 1)
      in [ BootStamp h p (word32At logBytes (4 * (p + 1))) (word32At logBytes (4 * p)) | p <- [start, start + 2 .. end - 2], p + 1 < words' ]

-- | Per stage, the counts from its 0x01 code to the matching 0x11 code in the same half (the
-- calls pair that way by their low bits: 0x1e7c/0x1fbc, 0x1f30/0x1f48, 0x1d40/0x1d70) [INFERENCE:
-- begin and end of one stage].
bootStages :: [BootStamp] -> [((Int, Word32), Word32)]
bootStages stamps =
  [ ((stampHalf b, stage), stampCounter e - stampCounter b)
  | b <- stamps, stampCode b .&. 0xff000000 == 0x01000000
  , let stage = stampCode b .&. 0x00ffffff
  , e : _ <- [[e | e <- stamps, stampHalf e == stampHalf b, stampPosition e > stampPosition b, stampCode e == 0x11000000 + stage]] ]

-- | Counts between consecutive entries of one half, in write order.
bootSteps :: [BootStamp] -> [((Int, Word32, Word32), Word32)]
bootSteps stamps =
  [ ((stampHalf a, stampCode a, stampCode b), stampCounter b - stampCounter a)
  | h <- [0, 1], let own = filter ((== h) . stampHalf) stamps, (a, b) <- zip own (drop 1 own) ]

stageJson :: [((Int, Word32), Word32)] -> [Value]
stageJson rows = [object ["half" .= h, "stage" .= hex8 s, "counts" .= n] | ((h, s), n) <- rows]

stepJson :: [((Int, Word32, Word32), Word32)] -> [Value]
stepJson rows = [object ["half" .= h, "from" .= hex8 a, "to" .= hex8 b, "counts" .= n] | ((h, a, b), n) <- rows]

-- | A core's panic record: the first panic (the cause, never overwritten) and the count of every
-- panic, so `later_panics` followed it.
panicJson :: Resolution -> PanicRecord -> Value
panicJson resolution p = object
  [ "core" .= panicCore p, "count" .= panicCount p, "later_panics" .= (max 1 (panicCount p) - 1)
  , "cause" .= object
      [ "clock" .= panicClock p, "task" .= panicTask p, "pc" .= code resolution (panicPc p), "lr" .= code resolution (panicLr p)
      , "location" .= hex8 (panicLocation p) ] ]

-- | One core's exception record and its hook's state.
exceptionJson :: Resolution -> Int -> ExceptionRecord -> Value
exceptionJson resolution core e = object
  [ "core" .= core
  , "installed" .= (exceptionInstalled e == 1)
  , "stock_hook" .= code resolution (exceptionHook e)
  , "count" .= exceptionCount e
  , "skipped_inside_hook" .= exceptionSkipped e
  , "recorded" .= recorded
  , "first" .= if not recorded then Nothing else Just (object
      [ "type" .= exceptionTypeName (exceptionType e), "clock" .= exceptionClock e
      , "pc" .= code resolution (exceptionPc e)
      , "lr" .= code resolution (exceptionLr e), "sp" .= hex8 (exceptionSp e)
      , "interrupted_mode" .= modeName (exceptionSpsr e), "exception_mode" .= modeName (exceptionCpsr e)
      , "lr_sp_are" .= (if exceptionSpsr e .&. 0x1f == exceptionCpsr e .&. 0x1f
          then "the exception mode's own: the interrupted mode is the exception mode, whose LR the exception replaced" :: String
          else "the interrupted mode's")
      , "spsr" .= hex8 (exceptionSpsr e), "thumb" .= testBit (exceptionSpsr e) 5
      , "fsr" .= hex8 (exceptionFsr e), "far" .= hex8 (exceptionFar e)
      , "fault_status" .= (if exceptionType e `elem` [3, 4] then Just (faultStatus (exceptionFsr e)) else Nothing)
      , "write" .= (if exceptionType e == 4 then Just (testBit (exceptionFsr e) 11) else Nothing)
      , "instruction" .= (if exceptionType e `elem` [1, 2] then Just (hex8 (exceptionInstruction e)) else Nothing) ]) ]
  where recorded = exceptionMagicWord e == exceptionMagic

-- | The PMSA fault status FS[4:0] = FSR bit 10 and bits 3..0 (ARM DDI 0406C, PMSA fault status
-- encodings).
faultStatus :: Word32 -> String
faultStatus fsr = case (fsr `shiftR` 6) .&. 0x10 .|. fsr .&. 0xf of
  0x00 -> "background"
  0x01 -> "alignment"
  0x02 -> "debug event"
  0x08 -> "synchronous external abort"
  0x0d -> "permission"
  0x16 -> "asynchronous external abort"
  0x18 -> "asynchronous parity error"
  0x19 -> "synchronous parity error"
  other -> "status " ++ hex8 other

modeName :: Word32 -> String
modeName psr = case psr .&. 0x1f of
  0x10 -> "user"
  0x11 -> "fiq"
  0x12 -> "irq"
  0x13 -> "svc"
  0x17 -> "abort"
  0x1b -> "undefined"
  0x1f -> "system"
  other -> "mode " ++ hex8 other

-- | An address with the stock function containing it and the shim rows naming it.
code :: Resolution -> Word32 -> Value
code resolution address = object
  [ "address" .= hex8 address
  , "function" .= fmap (\(start, bytes, name) -> object ["name" .= name, "start" .= hex8 start, "bytes" .= bytes]) (functionAt resolution address)
  , "shim_rows" .= M.findWithDefault [] address (resolutionShims resolution) ]

postResult :: Word32 -> String
postResult word = case word .&. 0xff of
  0 -> "posted"
  1 -> "TooLong"
  2 -> "NoBlock"
  3 -> "kernel error " ++ show ((word `shiftR` 8) .&. 0xff)
  _ -> "result " ++ hex8 word

lensEffect :: Word32 -> String
lensEffect word = case word of
  0 -> "NoLensDrive"
  1 -> "DirectDrive"
  2 -> "DriveThroughImageBridge"
  3 -> "Unclassified"
  _ -> "effect " ++ hex8 word

milestoneName :: Word32 -> String
milestoneName word = case word of
  0 -> "trace-init"
  1 -> "bank-entry"
  2 -> "root-enable"
  3 -> "first-frame-submitted"
  4 -> "first-idle"
  _ -> show word

typedEvent :: Resolution -> Int -> String -> Integer -> Bool -> Record -> Event
typedEvent resolution core ring index trusted record =
  Event core ring index (recordClock record) (recordSite record) (kindName kind) (recordContext record) (a, b) trusted interface result
    (("site_name" .= M.lookup (recordSite record) (resolutionSites resolution)) : detail)
  where
    kind = fromMaybe Milestone (kindFromByte (recordKindByte record))
    a = recordWord0 record
    b = recordWord1 record
    queueOperation = "queue=" ++ show ((a `shiftR` 16) .&. 0xff) ++ " op=" ++ hex4 (fromIntegral (a .&. 0xffff))
    (interface, result, detail) = case kind of
      RetainedEnter -> ("retained " ++ hex8 a, Nothing, ["target" .= code resolution a, "return_address" .= code resolution b])
      RetainedReturn -> ("retained " ++ hex8 a, Just (hex8 b), ["target" .= code resolution a])
      PeerPost -> ("peer " ++ queueOperation, Just (postResult b), ["sender" .= (a `shiftR` 24)])
      PeerRefused -> ("peer " ++ queueOperation, Just ("refused " ++ lensEffect b), ["sender" .= (a `shiftR` 24)])
      KernelPost -> ("kernel-post " ++ queueOperation, Just (postResult b), [])
      StorageUntrusted -> ("storage-untrusted", Just ("refused command " ++ hex8 a), ["guard_site" .= hex4 (recordSite record), "detail" .= hex8 b])
      PersistRefused ->
        ( "persist " ++ (case a `shiftR` 28 of 1 -> "program"; 2 -> "erase"; n -> show n) ++ " record-kind " ++ show ((a `shiftR` 24) .&. 0xf) ++ " bank " ++ show ((a `shiftR` 20) .&. 0xf)
        , Just "refused", ["offset" .= hex8 b, "length" .= (a .&. 0xfffff)] )
      Halt -> ("halt site=" ++ hex4 (recordSite record) ++ " class=" ++ hex8 a, Just (hex8 b), [])
      HeapRefusal -> ("heap-refusal", Just ("increment " ++ hex8 b), ["break" .= hex8 a])
      Panic -> ("panic", Nothing, ["pc" .= code resolution a, "lr" .= code resolution b])
      CompletionTimeout -> ("completion op=" ++ show a, Just ("timed out after " ++ show b), [])
      Milestone -> ("milestone " ++ milestoneName a, Nothing, ["argument" .= hex8 b])
      Exception -> ( "exception " ++ exceptionTypeName (b `shiftR` 24), Nothing
                   , ["pc" .= code resolution a, "fault_status_bits" .= hex8 (b .&. 0x00ffffff)] )
