{-# LANGUAGE OverloadedStrings #-}
-- | A `read-ram` capture of the C1 read plan, with the image's symbols, to typed records. Retained
-- targets resolve to x70view function ranges and shim-register rows. A capture that ends early
-- decodes as far as it goes and names the windows it lacks.
module Replacement.Trace.Decode
  ( Capture (..), readCapture, captureName
  , Resolution (..), loadResolution, emptyResolution
  , Event (..), CounterValue (..), Gap (..), Decoded (..)
  , matchPlan, decodeCapture, decodedJson, hex8
  ) where

import Control.Monad (forM, unless, when)
import Data.Aeson (FromJSON (..), ToJSON (..), Value (..), object, withObject, (.:), (.:?), (.=))
import Data.Aeson.Types (Pair)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (isPrefixOf, stripPrefix)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, fromMaybe, isJust, mapMaybe)
import Data.Word (Word8, Word16, Word32)
import qualified Emulation.Sha256 as S
import qualified FujiAF.FirstStage as F
import Numeric (readHex, showHex)
import qualified Replacement.FixedImage.Layout as FL
import Replacement.Trace.Layout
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

-- | The plan generated from these symbols that equals the given plan document.
matchPlan :: [F.Symbol] -> B.ByteString -> Either String [Window]
matchPlan symbols document = do
  given <- parsePlan document
  candidates <- mapM (`planWindows` symbols) [LogStoreFull, LogStoreHeader]
  let shape windows = [(windowIndex w, windowAddress w, windowBytes w, windowPurpose w) | w <- windows]
  case filter ((== given) . shape) candidates of
    windows : _ -> Right windows
    [] -> Left "the plan is not the one generated from these symbols"

data Capture = Capture { captureWindows :: M.Map Int B.ByteString, captureJournal :: Bool, captureNotes :: [String] }

-- | One pass of a `read-ram` output directory. With `journal.v1`, a window counts only when its
-- `ram-read` record names this plan's address and length and the file matches its SHA-256; without
-- one (an emulator capture written without the transport), a file of the window's length counts.
readCapture :: FilePath -> Int -> [Window] -> IO Capture
readCapture directory pass windows = do
  let journalPath = directory </> "journal.v1"
      byIndex = M.fromList [(windowIndex w, w) | w <- windows]
  journal <- doesFileExist journalPath
  if journal
    then do
      text <- B.readFile journalPath
      let records = [r | line <- C.lines text, Just r <- [ramRead (C.unpack line)], ramPass r == pass]
      found <- forM records $ \r -> case M.lookup (ramIndex r) byIndex of
        Just w | windowAddress w == ramAddress r && windowBytes w == ramLength r -> do
          let path = directory </> captureName pass (windowAddress w)
          exists <- doesFileExist path
          if not exists then pure (Left ("journaled window " ++ show (ramIndex r) ++ " has no file")) else do
            bytes <- B.readFile path
            pure $ if B.length bytes == windowBytes w && S.sha256Hex (S.sha256 bytes) == ramSha r
              then Right (windowIndex w, bytes)
              else Left ("window " ++ show (ramIndex r) ++ " differs from its journal record")
        _ -> pure (Left ("journal record " ++ show (ramIndex r) ++ " is not a window of this plan"))
      pure (Capture (M.fromList [x | Right x <- found]) True [e | Left e <- found])
    else do
      found <- forM windows $ \w -> do
        let path = directory </> captureName pass (windowAddress w)
        exists <- doesFileExist path
        if not exists then pure Nothing else do
          bytes <- B.readFile path
          pure (if B.length bytes == windowBytes w then Just (windowIndex w, bytes) else Nothing)
      pure (Capture (M.fromList (catMaybes found)) False ["no journal.v1: windows taken from files by name and length"])

data RamRead = RamRead { ramPass, ramIndex :: Int, ramAddress :: Word32, ramLength :: Int, ramSha :: String }

-- | A `journal.v1` line `(1,"camera",tick,"ram-read","pass=P;index=I;address=0x..;length=N;purpose=..;sha256=..")`.
ramRead :: String -> Maybe RamRead
ramRead line = case reads line :: [((Int, String, String, String, String), String)] of
  [((1, "camera", _, "ram-read", body), _)] -> do
    let (front, sha) = breakLast ";sha256=" body
        fields = splitOn ';' front
    pass <- field "pass=" fields >>= readInt
    index <- field "index=" fields >>= readInt
    address <- field "address=0x" fields >>= readHexWord
    size <- field "length=" fields >>= readInt
    pure (RamRead pass index address size sha)
  _ -> Nothing
  where
    field prefix fields = case mapMaybe (stripPrefix prefix) fields of (x : _) -> Just x; [] -> Nothing
    readInt s = case reads s of [(n, "")] -> Just n; _ -> Nothing
    readHexWord s = case readHex s of [(n, "")] -> Just n; _ -> Nothing
    splitOn c s = case break (== c) s of (a, _ : rest) -> a : splitOn c rest; (a, []) -> [a]
    breakLast marker s = case [i | i <- [0 .. length s], marker `isPrefixOf` drop i s] of
      [] -> (s, "")
      found -> let i = last found in (take i s, drop (i + length marker) s)

-- | Where retained targets resolve.
data Resolution = Resolution
  { resolutionFunctions :: M.Map Word32 (Int, String)
  , resolutionShims :: M.Map Word32 [String]
  , resolutionSites :: M.Map Word16 String
  }

emptyResolution :: Resolution
emptyResolution = Resolution M.empty M.empty M.empty

-- | The decomp index's function-range rows (`//build-support:xm1-decomp-index` TSV), every
-- `replacement/*/shims.json` under a repository root, and optionally the variant's site table.
loadResolution :: FilePath -> FilePath -> Maybe FilePath -> IO Resolution
loadResolution rangesPath root sitesPath = do
  ranges <- B.readFile rangesPath >>= either fail pure . R.parseFunctionRanges
  units <- SC.loadUnits root
  sites <- case sitesPath of
    Nothing -> pure M.empty
    Just path -> do
      rows <- SC.readJson path :: IO [SiteRow]
      pure (M.fromList [(site, name) | SiteRow site name <- rows])
  pure Resolution
    { resolutionFunctions = M.fromList [(R.rangeAddress r, (R.rangeBytes r, R.rangeName r)) | r <- ranges]
    , resolutionShims = M.fromListWith (++)
        [ (address, [shim])
        | unit <- units, row <- SC.unitRows unit, let SC.ShimId shim = SC.rowId row
        , evidence <- SC.rowEvidence row, SC.GuestAddress address <- SC.evidenceTargets evidence ++ SC.evidenceAddresses evidence ]
    , resolutionSites = sites
    }

data SiteRow = SiteRow Word16 String
instance FromJSON SiteRow where
  parseJSON = withObject "site" $ \o -> do
    text <- o .: "site"
    name <- o .: "name"
    case text of
      '0' : 'x' : digits | [(n, "")] <- readHex digits, n <= (0xffff :: Integer) -> pure (SiteRow (fromIntegral n) name)
      _ -> fail ("site is not a 16-bit 0x number: " ++ text)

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

data CounterValue = CounterValue { counterCore :: Int, counterIndex :: Int, counterLabel :: String, counterValue :: Word32 }

instance ToJSON CounterValue where
  toJSON c = object ["core" .= counterCore c, "index" .= counterIndex c, "name" .= counterLabel c, "value" .= counterValue c]

instance FromJSON CounterValue where
  parseJSON = withObject "counter" $ \o -> CounterValue <$> o .: "core" <*> o .: "index" <*> o .: "name" <*> o .: "value"

-- | Per core: wrapping records lost to overwriting or to writes during the read, and whether the
-- wrapping ring's records are bracketed by the status re-read.
data Gap = Gap { gapCore :: Int, gapKeepFull :: Bool, gapWrappingLost :: Integer, gapBracketed :: Bool }

instance ToJSON Gap where
  toJSON g = object ["core" .= gapCore g, "keep_first_full" .= gapKeepFull g, "wrapping_lost" .= gapWrappingLost g, "bracketed" .= gapBracketed g]

instance FromJSON Gap where
  parseJSON = withObject "gap" $ \o -> Gap <$> o .: "core" <*> o .: "keep_first_full" <*> o .: "wrapping_lost" <*> o .: "bracketed"

data Decoded = Decoded
  { decodedEvents :: [Event], decodedCounters :: [CounterValue], decodedGaps :: [Gap]
  , decodedMissing :: [Window], decodedRest :: [Pair] }

decodedJson :: Decoded -> Value
decodedJson d = object $
  [ "schema" .= (1 :: Int)
  , "missing_windows" .= [object ["index" .= windowIndex w, "address" .= hex8 (windowAddress w), "length" .= windowBytes w, "purpose" .= windowPurpose w] | w <- decodedMissing d]
  , "events" .= decodedEvents d, "counters" .= decodedCounters d, "gaps" .= decodedGaps d ]
  ++ decodedRest d

-- | Bytes of `[address, address + size)` from the captured windows of one role, when all captured.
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

decodeCapture :: Resolution -> [F.Symbol] -> [Window] -> Capture -> Either String Decoded
decodeCapture resolution symbols windows capture = do
  traceSymbol <- F.lookupSymbol symbols "XM1_TRACE"
  let captured role = [(windowAddress w, bytes) | w <- windows, windowRole w == role, Just bytes <- [M.lookup (windowIndex w) (captureWindows capture)]]
      whole role = case [w | w <- windows, windowRole w == role] of
        [] -> Nothing
        ws@(first : _) -> bytesOf (captured role) (windowAddress first) (sum (map windowBytes ws))
      missing = [w | w <- windows, not (M.member (windowIndex w) (captureWindows capture))]
      base = F.symbolAddress traceSymbol
      alias = uncachedAlias base
      head' = whole TraceHead >>= \bytes -> either (const Nothing) (\h -> Just (h, bytes)) (parseHeader bytes)
      headError = whole TraceHead >>= either Just (const Nothing) . parseHeader
      statusHead = parseStatuses . B.take (coreCount * statusStride) . B.drop statusOffset . snd <$> head'
      statusAgain = parseStatuses <$> whole StatusAgain
      bank = whole BankRecord
      bankWord i = flip word32At (4 * i) <$> bank
  case head' of
    Just (header, _) | headerBase header /= base -> Left ("trace header base " ++ hex8 (headerBase header) ++ " is not XM1_TRACE " ++ hex8 base)
    _ -> pure ()
  let coreEvents core = case statusHead of
        Nothing -> ([], Nothing)
        Just statuses ->
          let status = statuses !! core
              keepRegion = captured (KeepFirst core)
              claimed = toInteger (keepClaimed status)
              keep = [ event core "keep-first" (toInteger i) (i < fromIntegral claimed) record
                     | i <- [0 .. keepCapacity - 1]
                     , Just bytes <- [bytesOf keepRegion (alias + fromIntegral (keepOffset core + recordBytes * i)) recordBytes]
                     , let record = parseRecord bytes, recordKindByte record /= 0, recordKindByte record < 0x80
                     , isJust (kindFromByte (recordKindByte record)) ]
              before = toInteger (wrapWritten status)
              bracket = (statusAgain >>= \again -> Just (toInteger (wrapWritten (again !! core)) + 1))
              accepted = case bracket of
                Just reached -> wrappingAccepted before reached
                Nothing -> wrappingAccepted before before
              wrapRegion = captured (Wrapping core)
              wrapping = [ event core "wrapping" index (isJust bracket) record { recordKindByte = kindByte .&. 0x7f }
                         | index <- accepted
                         , Just bytes <- [bytesOf wrapRegion (alias + fromIntegral (wrapOffset core + recordBytes * fromIntegral (index `mod` fromIntegral wrapCapacity))) recordBytes]
                         , let record = parseRecord bytes; kindByte = recordKindByte record
                         , kindByte .&. 0x7f /= 0, kindByte `shiftR` 7 == lapOf index
                         , isJust (kindFromByte (kindByte .&. 0x7f)) ]
              lost = case accepted of (first : _) -> first; [] -> before
          in (keep ++ wrapping, Just (Gap core (claimed >= toInteger keepCapacity) lost (isJust bracket)))
      eventsAndGaps = map coreEvents [0 .. coreCount - 1]
      counters = [ CounterValue core index (counterName index) value
                 | core <- [0 .. coreCount - 1]
                 , index <- [0 .. counterCapacity - 1]
                 , Just bytes <- [bytesOf (captured (Counters core)) (alias + fromIntegral (counterOffset core + 4 * index)) 4]
                 , let value = word32At bytes 0, value /= 0 ]
      event core ring index trusted record = typedEvent resolution core ring index trusted record
      haltWords name = do
        symbol <- either (const Nothing) Just (F.lookupSymbol symbols name)
        bytes <- whole (HaltRecord name)
        pure (object ["symbol" .= name, "address" .= hex8 (F.symbolAddress symbol), "words" .= [hex8 (word32At bytes i) | i <- [0, 4 .. B.length bytes - 4]]])
      logHeader = whole LogHeader
      rest =
        [ "trace_symbol" .= hex8 base
        , "capture" .= object ["journal" .= captureJournal capture, "notes" .= captureNotes capture, "windows" .= length windows, "captured" .= M.size (captureWindows capture)]
        , "preloaded_flag" .= (flip word32At 0 <$> whole Flag)
        , "bank_record" .= (bank >>= \b -> let w i = word32At b (4 * i) in Just (object
            [ "magic_ok" .= (w 0 == FL.recordMagic), "load_address" .= hex8 (w 1), "bytes" .= w 2
            , "crc32" .= hex8 (w 3), "build_id" .= hex8 (w 4), "bss" .= [hex8 (w 5), hex8 (w 6)] ]))
        , "heap_break" .= (hex8 . flip word32At 0 <$> whole HeapBreak)
        , "halt_records" .= mapMaybe (haltWords . fst) haltSymbols
        , "trace" .= (case head' of
            Nothing -> object ["readable" .= False, "refusal" .= fromMaybe "header window not captured" headError]
            Just (header, bytes) -> object
              [ "readable" .= True
              , "build_id" .= hex8 (headerBuildId header)
              , "build_id_matches_bank_record" .= ((== headerBuildId header) <$> bankWord 4)
              , "clock" .= object ["source" .= fourcc (headerClockSource header), "hz" .= headerClockHz header, "modulus" .= headerClockModulus header]
              , "halt_records" .= [object ["address" .= hex8 a, "bytes" .= n] | (a, n) <- headerHalts header]
              , "status" .= maybe [] (map statusJson) statusHead
              , "status_again" .= fmap (map statusJson) statusAgain
              , "panic" .= [ panicJson resolution p | p <- parsePanics (B.take (coreCount * panicStride) (B.drop panicOffset bytes)), panicMagicWord p == panicMagic ] ])
        , "boot_log" .= (fmap (\b -> [hex8 (word32At b i) | i <- [0, 4 .. B.length b - 4]]) (whole BootLog))
        , "log_store" .= (logHeader >>= \h -> Just (object
            [ "text" .= C.unpack (C.takeWhile (/= '\0') (B.take 0x1c h)), "capacity" .= word16At h 0x1c, "next_index" .= word16At h 0x1e
            , "tick" .= (flip word32At 0 <$> whole Tick)
            , "slots_read" .= length (slots (captured LogSlots))
            , "nonzero_slots" .= length (filter (B.any (/= 0)) (slots (captured LogSlots))) ]))
        ]
      slots region = [ bytes | i <- [0 .. (logStoreBytes - logStoreHeaderBytes) `div` 16 - 1]
                     , Just bytes <- [bytesOf region (logStoreAddress + fromIntegral logStoreHeaderBytes + fromIntegral (16 * i)) 16] ]
  when (null windows) (Left "empty plan")
  unless (M.size (captureWindows capture) <= length windows) (Left "more windows than the plan")
  pure (Decoded (concatMap fst eventsAndGaps) counters (mapMaybe snd eventsAndGaps) missing rest)

fourcc :: Word32 -> String
fourcc value = [toEnum (fromIntegral ((value `shiftR` (8 * i)) .&. 0xff)) | i <- [0 .. 3]]

statusJson :: Status -> Value
statusJson s = object
  [ "keep_claimed" .= keepClaimed s, "keep_committed" .= keepCommitted s, "keep_dropped" .= keepDropped s
  , "wrap_written" .= wrapWritten s, "wrap_active" .= wrapActive s, "wrap_contended" .= wrapContended s
  , "claim_lost" .= claimLost s, "counter_lost" .= counterLost s, "milestones" .= hex8 (milestones s), "panics" .= panics s
  , "pre_init_dropped" .= preInitDropped s ]

panicJson :: Resolution -> PanicRecord -> Value
panicJson resolution p = object
  [ "core" .= panicCore p, "count" .= panicCount p, "clock" .= panicClock p, "task" .= panicTask p
  , "pc" .= code resolution (panicPc p), "lr" .= code resolution (panicLr p), "location" .= hex8 (panicLocation p) ]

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
      PersistRefused ->
        ( "persist " ++ (case a `shiftR` 28 of 1 -> "program"; 2 -> "erase"; n -> show n) ++ " record-kind " ++ show ((a `shiftR` 24) .&. 0xf) ++ " bank " ++ show ((a `shiftR` 20) .&. 0xf)
        , Just "refused", ["offset" .= hex8 b, "length" .= (a .&. 0xfffff)] )
      Halt -> ("halt site=" ++ hex4 (recordSite record) ++ " class=" ++ hex8 a, Just (hex8 b), [])
      HeapRefusal -> ("heap-refusal", Just ("increment " ++ hex8 b), ["break" .= hex8 a])
      Panic -> ("panic", Nothing, ["pc" .= code resolution a, "lr" .= code resolution b])
      CompletionTimeout -> ("completion op=" ++ show a, Just ("timed out after " ++ show b), [])
      Milestone -> ("milestone " ++ milestoneName a, Nothing, ["argument" .= hex8 b])
