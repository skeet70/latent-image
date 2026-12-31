{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}

module Main (main) where

import Control.Exception (IOException, bracket, try)
import Control.Monad (forM_, unless)
import Data.Aeson (Value (..), eitherDecode, encode, object, toJSON, (.=))
import Data.IORef (atomicModifyIORef', newIORef)
import qualified Data.Aeson.Key as K
import qualified Data.Text as T
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Bits ((.&.), shiftR)
import Data.Either (isLeft)
import Data.Word (Word8, Word32)
import qualified Emulation.ContextCatalogue as Catalogue
import Emulation.ModalObservation
import Emulation.ModalWatchStream (readFinalModalWatchFrom)
import Emulation.WatchObservation
import EmulatorUsb (BridgeExchange, EmulatorStart (..), TraceHit (..), TraceHitCursor (..), TraceHitLimit (..), TraceHitPage (..), ModalResponse (..), bridgeModalObservationBegin, bridgeModalObservationReport, bridgeModalObservationEnd, startEmulator, stopEmulator, emulatorTraceHitTotal, emulatorTraceHitPage, emulatorWatchStateToFile, emulatorWatchStateRaw, emulatorWatchEnd)
import Emulation.Sha256 (sha256, sha256Hex)
import Emulation.UiTrajectory (checkModalObserverConfiguration, decodeTrajectories)
import Emulation.RenderStackDiagnostic
import Replacement.RuntimeHelpers.CopyRoutine (CopyRoutine (..), ownedCopy, stockCopy)
import Replacement.ModalRuntime.RenderStackEvidence (StackAddress (..))
import qualified FujiAF.RamPush as Ram
import qualified RamPushLayout as Layout
import Numeric (showHex)
import System.Directory (getTemporaryDirectory, removePathForcibly)
import System.Environment (getArgs, getExecutablePath)
import System.FilePath ((</>), takeDirectory)
import System.Exit (ExitCode (..), exitFailure, exitWith)
import System.IO (IOMode (ReadMode), hFlush, hIsEOF, stdin, stdout, withBinaryFile)
import System.Posix.Files (createSymbolicLink, fileMode, getFileStatus, isRegularFile)
import System.Posix.Temp (mkdtemp)

range :: Word32 -> Word32 -> WatchRange
range low high = either error id (watchRange (watchAddress low) (watchAddress high))

limit :: WatchLimit
limit = either error id (watchLimit 4096)

cpu :: Int -> Word32 -> Word32 -> Int -> Integer -> Value
cpu core address physical bytes clock = object
  [ "source" .= ("cpu-write" :: String), "address" .= address, "physical" .= physical
  , "size" .= bytes, "value" .= (0 :: Int), "before" .= replicate bytes (0 :: Int)
  , "byte_order" .= ("little" :: String), "core" .= core, "pc" .= (0x10000 + core * 4)
  , "instructions" .= clock, "tick" .= clock
  ]

transfer :: String -> Word32 -> Int -> Value
transfer source physical bytes = object
  [ "source" .= source, "address" .= physical, "physical" .= physical, "size" .= bytes
  , "core" .= Null, "pc" .= Null, "instructions" .= Null, "tick" .= Null
  ]

observe :: [WatchRange] -> [Value] -> Either String ArrayWriteReport
observe ranges records = do
  let spans = [let (low, high) = watchRangeBounds span_ in [low, high] | span_ <- ranges]
      classes = [object ["range" .= span_, "kinds" .= (["cpu-write", "host-write", "model-bus-write"] :: [String])] | span_ <- spans]
      watchedSpans = [let (low, high) = watchRangeBounds span_ in [low, high] | span_ <- unionWatchRanges ranges]
  acknowledgement <- parseFixedWatchAck (object
    [ "armed" .= True, "ranges" .= watchedSpans, "views" .= ("fixed" :: String), "classes" .= classes ])
  observation <- parseFixedWatchObservation limit (object
    [ "enabled" .= True, "ranges" .= watchedSpans, "records" .= records, "violation" .= Null
    , "views" .= ("fixed" :: String), "classes" .= classes ])
  summarizeArrayWrites limit ranges [] acknowledgement observation


set :: K.Key -> Value -> Value -> Value
set key value (Object fields) = Object (KM.insert key value fields)
set _ _ value = value

get :: K.Key -> Value -> Value
get key (Object fields) = maybe Null id (KM.lookup key fields)
get _ _ = Null

writerEnvelope :: [Value] -> (Value, Value)
writerEnvelope records =
  let spans = [[0x01467588, 0x01467840 :: Word32]]
      classes = [object ["range" .= span_, "kinds" .= (["cpu-write", "host-write", "model-bus-write"] :: [String])] | span_ <- spans]
  in (object ["armed" .= True, "ranges" .= spans, "views" .= ("fixed" :: String), "classes" .= classes],
      object ["enabled" .= True, "ranges" .= spans, "records" .= records, "violation" .= Null,
        "views" .= ("fixed" :: String), "classes" .= classes])

auditEnvelope :: WatchLimit -> Value -> Value -> Either String ArrayWriteReport
auditEnvelope bound ack state = do
  acknowledgement <- parseFixedWatchAck ack
  observation <- parseFixedWatchObservation bound state
  summarizeArrayWrites bound [modalArrayRange] [] acknowledgement observation

permitLimit :: ModalLimit
permitLimit = either error id (modalLimit 4)

permitCounts :: Value
permitCounts = object
  [ "observations" .= (0 :: Int), "entries" .= (0 :: Int), "owned_handoffs" .= (0 :: Int)
  , "fallback_handoffs" .= (0 :: Int), "returns" .= (0 :: Int), "active_frames" .= (0 :: Int)
  , "peak_core_depth" .= (0 :: Int) ]

permitEnvelope :: Value
permitEnvelope = object
  [ "enabled" .= False, "policy" .= ("stock-baseline" :: String), "counts" .= permitCounts
  , "stock_fetches" .= ([] :: [Value]), "captured_domains" .= ([] :: [Value]), "failure" .= Null
  , "physical_fetch_coverage" .= False, "task_identity_verified" .= False
  , "physical_guard" .= Null, "task_entries" .= ([] :: [Value]), "lifetime" .= Null, "watch" .= Null
  , "context_source_spans" .= (0 :: Int) ]

domain :: Value
domain = object
  [ "core" .= (1 :: Int), "pc" .= (0x00bfb0a0 :: Word32), "instructions" .= (18446744073709551615 :: Integer)
  , "controller" .= (0xffffffff :: Word32), "state" .= (0xffffffff :: Word32), "event" .= (0xffffffff :: Word32) ]

permitTests :: IO ()
permitTests = do
  stock <- either error pure (modalStock (B.replicate 0xfc 0))
  request <- either error pure (modalRequest stock Nothing permitLimit)
  let requestJson = modalBeginRequestJson request
  check "baseline request encodes all required null extents" $
    get "linked" requestJson == Null && get "seam" requestJson == Null && get "owned" requestJson == Null
      && get "stock" requestJson /= Null && get "command" requestJson == String "modal-observation-begin"
  check "partial stock source refuses" (isLeft (modalStock (B.replicate 0xf8 0)))
  check "zero and excessive modal limits refuse" (isLeft (modalLimit 0) && isLeft (modalLimit 65537))
  linked <- either error pure (modalLinked (watchAddress 0x10000) (B.replicate 128 0))
  let helpers = ModalHelpers (range 0x10060 0x10070) (range 0x10070 0x10080)
  scope <- either error pure (modalScope linked (range 0x10000 0x10038) (range 0x10038 0x10060) helpers (Just (watchAddress 0x10060)))
  scopedRequest <- either error pure (modalRequest stock (Just (linked, scope)) permitLimit)
  let scopedJson = modalBeginRequestJson scopedRequest
  check "separate linked owned prehook is encoded" (get "owned_prehook" scopedJson == Number 0x10060)
  check "both complete helper extents are encoded" (get "helpers" scopedJson == array
    [array [Number 0x10060, Number 0x10070], array [Number 0x10070, Number 0x10080]])
  check "stock helper extents are empty" (get "helpers" requestJson == array [])
  check "unmapped prehook refuses" (isLeft (modalScope linked (range 0x10000 0x10038) (range 0x10038 0x10060) helpers (Just (watchAddress 0x20000))))
  check "baseline request round trips" (parseModalBeginRequest requestJson == Right request)
  check "scoped request round trips" (parseModalBeginRequest scopedJson == Right scopedRequest)
  check "null optional baseline prehook is accepted" (parseModalBeginRequest (set "owned_prehook" Null requestJson) == Right request)
  let malformedRequests =
        [ ("unknown key", set "extra" Null requestJson)
        , ("wrong command", set "command" (String "other") requestJson)
        , ("non-byte source", set "stock" (toArray [Number 256]) requestJson)
        , ("partial source", set "stock" (toArray [Number 0]) requestJson)
        , ("zero limit", set "limit" (Number 0) requestJson)
        , ("u64 overflowing limit", set "limit" (Number 18446744073709551616) requestJson)
        , ("baseline linked source", set "linked" (get "linked" scopedJson) requestJson)
        , ("baseline owned prehook", set "owned_prehook" (Number 0x10060) requestJson)
        , ("scoped missing owned", set "owned" Null scopedJson)
        , ("missing helper extents", case scopedJson of Object fields -> Object (KM.delete "helpers" fields); other -> other)
        , ("empty helper extents", set "helpers" (array []) scopedJson)
        , ("partial helper list", set "helpers" (array [array [Number 0x10060, Number 0x10070]]) scopedJson)
        , ("extra helper extent", set "helpers" (array [array [Number 0x10060, Number 0x10070], array [Number 0x10070, Number 0x10078], array [Number 0x10078, Number 0x10080]]) scopedJson)
        , ("overlapping helpers", set "helpers" (array [array [Number 0x10060, Number 0x10074], array [Number 0x10070, Number 0x10080]]) scopedJson)
        , ("helper overlaps owned dispatcher", set "helpers" (array [array [Number 0x1005c, Number 0x10070], array [Number 0x10070, Number 0x10080]]) scopedJson)
        , ("helper outside linked text", set "helpers" (array [array [Number 0x10060, Number 0x10070], array [Number 0x10080, Number 0x10084]]) scopedJson)
        , ("helper entry differs from capture point", set "owned_prehook" (Number 0x10064) scopedJson)
        , ("stock request with helper code", set "helpers" (get "helpers" scopedJson) requestJson)
        , ("short seam", set "seam" (toArray [Number 0x10000, Number 0x10034]) scopedJson)
        , ("overlapping extents", set "owned" (toArray [Number 0x10034, Number 0x10060]) scopedJson)
        , ("unaligned prehook", set "owned_prehook" (Number 0x10061) scopedJson)
        , ("address overflow", set "owned_prehook" (Number 4294967296) scopedJson)
        ]
  mapM_ (\(label, value) -> check ("modal request refuses " ++ label) (isLeft (parseModalBeginRequest value))) malformedRequests
  check "linked source overflowing address space refuses" (isLeft (modalLinked (watchAddress 0xfffffff0) (B.replicate 32 0)))
  disabled <- either error pure (parseModalReport permitLimit permitEnvelope)
  check "disabled finished report is accepted" (checkModalEnd disabled == Right ())
  check "disabled begin refuses" (isLeft (checkModalBegin request disabled))
  begun <- either error pure (parseModalReport permitLimit (set "enabled" (Bool True) permitEnvelope))
  check "enabled empty baseline begins" (checkModalBegin request begun == Right ())
  stopped <- either error pure (parseModalReport permitLimit
    (set "counts" (set "observations" (Number 1) permitCounts) (set "enabled" (Bool True) permitEnvelope)))
  check "begin can sample an existing preexecution stop" (checkModalBegin request stopped == Right ())
  check "active observer cannot end" (isLeft (checkModalEnd begun))
  check "wrong policy cannot begin" (isLeft (checkModalBegin scopedRequest begun))
  let captures = set "captured_domains" (toArray [domain]) permitEnvelope
  captured <- either error pure (parseModalReport permitLimit captures)
  check "full u32 registers and u64 clock survive independently of monitor count" (modalReportJson captured == captures)
  let stockPoint = object ["core" .= (0 :: Int), "pc" .= (0x00bfb02c :: Word32), "instructions" .= (0 :: Int)]
      rejectedFetch = set "stock_fetches" (toArray [stockPoint]) (set "failure" (String "body fetch without entry") permitEnvelope)
  fetchFailure <- either error pure (parseModalReport permitLimit rejectedFetch)
  check "failed fetch evidence survives rejected monitor admission" (modalReportJson fetchFailure == rejectedFetch)
  let invalidReports =
        [ ("extra response key", set "extra" Null permitEnvelope)
        , ("missing response key", case permitEnvelope of Object fields -> Object (KM.delete "failure" fields); other -> other)
        , ("unknown policy", set "policy" (String "qualified") permitEnvelope)
        , ("physical coverage claim", set "physical_fetch_coverage" (Bool True) permitEnvelope)
        , ("task identity claim", set "task_identity_verified" (Bool True) permitEnvelope)
        , ("negative counter", set "counts" (set "entries" (Number (-1)) permitCounts) permitEnvelope)
        , ("fractional counter", set "counts" (set "observations" (Number 0.5) permitCounts) permitEnvelope)
        , ("u64 counter overflow", set "counts" (set "observations" (Number 18446744073709551616) permitCounts) permitEnvelope)
        , ("observation bound", set "counts" (set "observations" (Number 5) permitCounts) permitEnvelope)
        , ("count exceeds observations", set "counts" (set "returns" (Number 1) permitCounts) permitEnvelope)
        , ("domain bound", set "captured_domains" (toArray (replicate 5 domain)) permitEnvelope)
        , ("stock fetch bound", set "stock_fetches" (toArray (replicate 5 stockPoint)) permitEnvelope)
        , ("noncanonical stock fetch", set "stock_fetches" (toArray [set "pc" (Number 0x40bfb02c) stockPoint]) permitEnvelope)
        , ("entry branch is not stock body", set "stock_fetches" (toArray [set "pc" (Number 0x00bfb028) stockPoint]) permitEnvelope)
        , ("core outside machine", set "captured_domains" (toArray [set "core" (Number 2) domain]) permitEnvelope)
        , ("register overflow", set "captured_domains" (toArray [set "controller" (Number 4294967296) domain]) permitEnvelope)
        , ("unaligned PC", set "captured_domains" (toArray [set "pc" (Number 0x00bfb0a1) domain]) permitEnvelope)
        , ("malformed capture", set "captured_domains" (toArray [set "extra" Null domain]) permitEnvelope)
        , ("unknown failure form", set "failure" (Bool True) permitEnvelope)
        ]
  mapM_ (\(label, value) -> check ("modal report refuses " ++ label) (isLeft (parseModalReport permitLimit value))) invalidReports
  failed <- either error pure (parseModalReport permitLimit (set "failure" (String "unfinished frame") (set "enabled" (Bool True) permitEnvelope)))
  check "failed end preserves enabled evidence" (modalReportEnabled failed && modalReportFailure failed == Just "unfinished frame"
    && isLeft (checkModalEnd failed))
  unfinished <- either error pure (parseModalReport permitLimit (set "counts"
    (set "active_frames" (Number 1) (set "observations" (Number 1) permitCounts)) permitEnvelope))
  check "disabled report with unfinished frames refuses end" (isLeft (checkModalEnd unfinished))
  let source = object ["core" .= (0 :: Int), "vector" .= (0x18 :: Word32),
        "bank_transfer" .= (0x40208 :: Word32), "status" .= (0x40360 :: Word32),
        "returning" .= (0x40364 :: Word32), "adapter" .= ("board" :: String)]
      emptyEarlier = object ["total" .= (0 :: Int), "dropped" .= (0 :: Int), "coverage_complete" .= True,
        "target_post_prefix_lr" .= Null, "vector_lr_subtract" .= (4 :: Int),
        "matching_events" .= ([] :: [Value]), "raw_equal_wrong_phase_events" .= ([] :: [Value]),
        "normalization_underflow_events" .= ([] :: [Value]), "retained" .= ([] :: [Value])]
      passive = object ["core" .= (0 :: Int), "source" .= source, "started" .= (1 :: Int), "completed" .= (1 :: Int),
        "native_events" .= (4 :: Int), "active" .= False, "failure" .= Null,
        "certificates_issued" .= (0 :: Int), "certificates_consumed" .= (0 :: Int),
        "task_identity_verified" .= False, "production_admission" .= False, "certificate" .= Null,
        "context" .= ("bounded context" :: String), "native_evidence" .= ([] :: [Value]),
        "first_irq" .= Null, "earlier_irq_provenance" .= emptyEarlier]
      stillFailed = set "preservation_shadow" passive (modalReportJson failed)
  shadowedFailure <- either error pure (parseModalReport permitLimit stillFailed)
  check "unconsumed shadow evidence cannot consume the failed production handoff"
    (isLeft (checkModalEnd shadowedFailure) && modalReportFailure shadowedFailure == modalReportFailure failed)
  check "shadow evidence cannot assert production authority without a one-use certificate"
    (isLeft (parseModalReport permitLimit (set "preservation_shadow" (set "production_admission" (Bool True) passive) permitEnvelope)))
  let tcm = [Null, object ["address" .= (0x70000000 :: Word32), "bytes" .= (8192 :: Int)]]
      certificateSource address word = object ["address" .= (address :: Word32),
        "physical" .= (address :: Word32), "word" .= (word :: Word32), "tcm" .= tcm]
      certificate = object [
        "task" .= ("TaskIdentity primary task 1" :: String),
        "publication_count" .= (226 :: Int), "forward" .= (226 :: Int), "reverse" .= (226 :: Int),
        "retirement_source" .= certificateSource 0x00bfb028 0xe92d4ff0,
        "status_source" .= certificateSource 0x00040360 0xe169f001,
        "return_source" .= certificateSource 0x00040364 0xe8fdd00f,
        "old_svc_spsr" .= (0x53 :: Word32), "entry_cpsr" .= (0x80000153 :: Word32),
        "returned_cpsr" .= (0x80000053 :: Word32), "frame_address" .= (10800532 :: Word32),
        "frame_physical" .= (10800532 :: Word32),
        "frame_words" .= ([0, 9717120, 1, 9717124, 1074099628, 9, 1074087392, 10800572, 12565776] :: [Word32])]
      certified = set "certificates_issued" (Number 1)
        (set "certificates_consumed" (Number 1)
          (set "task_identity_verified" (Bool True)
            (set "production_admission" (Bool True)
              (set "certificate" certificate passive))))
      admittedLifetime = set "rollback_core" (Number 0) (completedReceipt 226)
      admittedEnvelope = set "preservation_shadow" certified
        (set "lifetime" admittedLifetime (completedEnvelope 226))
      statusSource = get "status_source" certificate
      wrongStatusAddress = set "certificate" (set "status_source"
        (set "address" (Number 0) statusSource) certificate) certified
      wrongStatusPhysical = set "certificate" (set "status_source"
        (set "physical" (Number 0x40364) statusSource) certificate) certified
      mixedHandoffs = set "started" (Number 2) (set "completed" (Number 2) certified)
  check "an admitted certificate binds its exact source plan and enclosing lifetime receipt"
    (not (isLeft (parseModalReport permitLimit admittedEnvelope)))
  check "admission refuses a certificate from another instruction address"
    (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" wrongStatusAddress (set "lifetime" admittedLifetime (completedEnvelope 226)))))
  check "admission refuses a certificate from another physical instruction"
    (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" wrongStatusPhysical (set "lifetime" admittedLifetime (completedEnvelope 226)))))
  check "admission refuses a missing enclosing lifetime receipt"
    (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" certified (set "lifetime" Null (completedEnvelope 226)))))
  check "admission refuses a different enclosing publication epoch"
    (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" certified (set "lifetime"
        (set "rollback_core" (Number 0) (completedReceipt 225)) (completedEnvelope 226)))))
  check "ordinary strict-equality handoffs do not need certificate issuance"
    (not (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" mixedHandoffs (set "lifetime" admittedLifetime (completedEnvelope 226))))))
  let outerFailedShadow = set "production_admission" (Bool False) certified
      outerFailedEnvelope = set "failure" (String "outer guard failed")
        (set "physical_fetch_coverage" (Bool False)
          (set "task_identity_verified" (Bool False)
            (set "preservation_shadow" outerFailedShadow
              (set "lifetime" admittedLifetime (completedEnvelope 226)))))
  outerFailed <- either error pure (parseModalReport permitLimit outerFailedEnvelope)
  check "an enclosing failure clears admission but retains consumed-certificate identity"
    (isLeft (checkModalEnd outerFailed))
  let
      verifiedThenFailed = set "failure" (String "late packet")
        (set "certificates_issued" (Number 1)
          (set "certificates_consumed" (Number 1)
            (set "task_identity_verified" (Bool True)
              (set "certificate" certificate passive))))
  check "a later shadow failure retains an already verified one-use task identity without admission"
    (not (isLeft (parseModalReport permitLimit
      (set "preservation_shadow" verifiedThenFailed permitEnvelope))))
  let vectorEvent = object ["instructions" .= (101 :: Int), "address" .= (0x18 :: Word32),
        "physical" .= (0x18 :: Word32), "bytes" .= (4 :: Int), "progress" .= (0 :: Int),
        "pstate" .= (0x800001d2 :: Word32), "tcm" .= [Null, object ["address" .= (0x70000000 :: Int), "bytes" .= (8192 :: Int)]],
        "word" .= (0xea000000 :: Word32),
        "cpsr" .= (0x800001d2 :: Word32), "irq_spsr" .= (0x800001d3 :: Word32),
        "sp" .= (0xa4cd00 :: Word32), "lr" .= (0x69cc04 :: Word32)]
      rawEqualVector = set "lr" (Number 0x69cc00) vectorEvent
      underflowVector = set "lr" (Number 3) vectorEvent
      unmaskedVector = set "cpsr" (Number 0x800000d2) vectorEvent
      earlier = object ["total" .= (1 :: Int), "dropped" .= (0 :: Int), "coverage_complete" .= True,
        "target_post_prefix_lr" .= (0x69cc00 :: Word32), "vector_lr_subtract" .= (4 :: Int),
        "matching_events" .= [vectorEvent], "raw_equal_wrong_phase_events" .= ([] :: [Value]),
        "normalization_underflow_events" .= ([] :: [Value]), "retained" .= [vectorEvent]]
      rawEqualEarlier = set "matching_events" (toArray ([] :: [Value]))
        (set "raw_equal_wrong_phase_events" (toArray [rawEqualVector])
          (set "retained" (toArray [rawEqualVector]) earlier))
      underflowEarlier = set "matching_events" (toArray ([] :: [Value]))
        (set "normalization_underflow_events" (toArray [underflowVector])
          (set "retained" (toArray [underflowVector]) earlier))
      unmaskedEarlier = set "matching_events" (toArray [unmaskedVector])
        (set "retained" (toArray [unmaskedVector]) earlier)
      withEarlier = set "preservation_shadow" (set "earlier_irq_provenance" earlier passive) permitEnvelope
  check "passive shadow accepts a phase-normalized earlier IRQ match"
    (not (isLeft (parseModalReport permitLimit withEarlier)))
  check "passive shadow classifies raw-equal LR values as wrong-phase evidence"
    (not (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "earlier_irq_provenance" rawEqualEarlier passive) permitEnvelope))))
  check "passive shadow classifies vector LR subtraction underflow"
    (not (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "earlier_irq_provenance" underflowEarlier passive) permitEnvelope))))
  check "passive shadow refuses a raw-equal LR as a normalized match"
    (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "earlier_irq_provenance"
        (set "matching_events" (toArray [rawEqualVector])
          (set "raw_equal_wrong_phase_events" (toArray ([] :: [Value])) rawEqualEarlier)) passive)
      permitEnvelope)))
  check "passive shadow refuses inconsistent earlier IRQ retention counters"
    (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "earlier_irq_provenance" (set "dropped" (Number 1) earlier) passive) permitEnvelope)))
  check "passive shadow refuses an unmasked earlier IRQ vector event"
    (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "earlier_irq_provenance" unmaskedEarlier passive)
      permitEnvelope)))
  check "shadow plan separates the architectural IRQ vector from authenticated bank-transfer code"
    (isLeft (parseModalReport permitLimit (set "preservation_shadow"
      (set "source" (set "vector" (Number 0x40208) source) passive) permitEnvelope)))
 where
  toArray values = get "values" (object ["values" .= values])

scopedRouteTests :: IO ()
scopedRouteTests = do
  let counts = object
        [ "observations" .= (4 :: Int), "entries" .= (2 :: Int), "owned_handoffs" .= (1 :: Int)
        , "fallback_handoffs" .= (1 :: Int), "returns" .= (2 :: Int), "active_frames" .= (0 :: Int)
        , "peak_core_depth" .= (1 :: Int) ]
      captured75 = set "controller" (Number 75) domain
      capture values = get "values" (object ["values" .= values])
      scoped = set "policy" (String "scoped-owned75") (completedEnvelope 224)
      mixed = set "counts" counts (set "captured_domains" (capture [captured75]) scoped)
      withCount key value = set "counts" (set key (Number value) counts) mixed
      rejected =
        [ ("empty route", scoped)
        , ("owned-only route", set "counts" (set "owned_handoffs" (Number 2) (set "fallback_handoffs" (Number 0) counts)) mixed)
        , ("fallback-only route", set "counts" (set "owned_handoffs" (Number 0) (set "fallback_handoffs" (Number 2) counts)) mixed)
        , ("entries exceed handoffs", withCount "entries" 3)
        , ("handoffs exceed entries", withCount "owned_handoffs" 2)
        , ("missing return", withCount "returns" 1)
        , ("extra return", withCount "returns" 3)
        , ("missing captured domain", set "captured_domains" (capture ([] :: [Value])) mixed)
        , ("no controller75 domain", set "captured_domains" (capture [domain]) mixed)
        , ("stock policy", set "policy" (String "stock-baseline") mixed)
        , ("monitor failure", set "failure" (String "unfinished frame") mixed)
        , ("active monitor", set "enabled" (Bool True) mixed)
        , ("active frame", withCount "active_frames" 1)
        ]
  clean <- either error pure (parseModalReport permitLimit mixed)
  check "finished mixed scoped route is accepted" (checkScopedModalRoute clean == Right ())
  varied <- either error pure (parseModalReport permitLimit
    (set "captured_domains" (capture [domain, set "state" (Number 0) (set "event" (Number 0) captured75), captured75]) mixed))
  check "captured samples need not match entry totals or specific state/event values" (checkScopedModalRoute varied == Right ())
  stock <- either error pure (parseModalReport permitLimit permitEnvelope)
  check "stock diagnostic end accepts zero observations" (checkModalEnd stock == Right ())
  mapM_ (\(label, value) ->
    check ("scoped route refuses " ++ label) (either (const True) (isLeft . checkScopedModalRoute) (parseModalReport permitLimit value))) rejected

serve :: Value -> Value -> BridgeExchange
serve expected response request = do
  check "modal RPC sends the exact public protocol request" (eitherDecode request == Right expected)
  pure (BL.toStrict (encode response))

rpcTests :: IO ()
rpcTests = do
  stock <- either error pure (modalStock (B.replicate 0xfc 0))
  request <- either error pure (modalRequest stock Nothing permitLimit)
  let enabled = set "enabled" (Bool True) permitEnvelope
      reportCommand = object ["command" .= ("modal-observation-report" :: String)]
      endCommand = object ["command" .= ("modal-observation-end" :: String)]
  begun <- bridgeModalObservationBegin (serve (modalBeginRequestJson request) (set "ok" (Bool True) enabled)) request
  check "typed begin accepts enabled response" (either (const False) modalReportEnabled (modalParsedResponse begun))
  check "begin retains raw report" (modalRawResponse begun == enabled)
  disabled <- bridgeModalObservationReport (serve reportCommand (set "ok" (Bool True) permitEnvelope)) permitLimit
  check "typed report accepts disabled response" (either (const False) (not . modalReportEnabled) (modalParsedResponse disabled))
  ended <- bridgeModalObservationEnd (serve endCommand (set "ok" (Bool True) permitEnvelope)) permitLimit
  check "typed end accepts disabled finished response" (either (const False) (const True) (modalParsedResponse ended))
  let refusal = object ["ok" .= False, "message" .= ("active frame" :: String)]
  refused <- bridgeModalObservationEnd (serve endCommand refusal) permitLimit
  check "RPC refusal retains the complete raw reply" (modalRawResponse refused == refusal && isLeft (modalParsedResponse refused))
  activeEnd <- bridgeModalObservationEnd (serve endCommand (set "ok" (Bool True) enabled)) permitLimit
  check "RPC end cannot mistake active monitor for completion" (modalRawResponse activeEnd == enabled && isLeft (modalParsedResponse activeEnd))
  let malformed = set "extra" Null permitEnvelope
  malformedReport <- bridgeModalObservationReport (serve reportCommand (set "ok" (Bool True) malformed)) permitLimit
  check "malformed report remains available with parse failure" (modalRawResponse malformedReport == malformed && isLeft (modalParsedResponse malformedReport))
  undecodable <- bridgeModalObservationReport (\_ -> pure "\xff") permitLimit
  check "undecodable reply retains wire bytes" (get "wire_bytes" (modalRawResponse undecodable) == get "bytes" (object ["bytes" .= ([255] :: [Int])])
    && isLeft (modalParsedResponse undecodable))

check :: String -> Bool -> IO ()
check label ok = unless ok (putStrLn label >> exitFailure)

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  ["--shutdown-fixture-success"] -> shutdownBridgeFixture ExitSuccess
  ["--shutdown-fixture-failure"] -> shutdownBridgeFixture (ExitFailure 7)
  ["--watch-spool-fixture", mode] -> watchSpoolFixture mode
  ["--trace-page-fixture", mode] -> tracePageFixture (read mode)
  ["--owned-context", loaderA, loaderB, symbolsA, symbolsB] -> do
    inputs <- Catalogue.OwnedUnionCatalogueInputs <$> B.readFile loaderA <*> B.readFile loaderB
      <*> B.readFile symbolsA <*> B.readFile symbolsB
    runTests (Just inputs) []
  "--owned-context" : _ -> fail "usage: --owned-context LOADER_A LOADER_B SYMBOLS_A SYMBOLS_B"
  _ -> runTests Nothing arguments

shutdownBridgeFixture :: ExitCode -> IO ()
shutdownBridgeFixture status = do
  let send value = BL.hPut stdout (encode value <> "\n") >> hFlush stdout
      command expected = do
        line <- C.hGetLine stdin
        case eitherDecode (BL.fromStrict line) of
          Right value | get "command" value == String expected -> pure ()
          _ -> exitFailure
  send (object ["ok" .= True, "event" .= ("start-options" :: T.Text), "installed" .= ([] :: [Value])])
  command "start"
  send (object ["ok" .= True, "event" .= ("ready" :: T.Text), "checkpoint" .= object ["start" .= ("cold" :: T.Text), "directory" .= ("." :: T.Text)]])
  command "finish"
  send (object ["ok" .= True])
  exitWith status

shutdownTests :: IO ()
shutdownTests = do
  executable <- getExecutablePath
  forM_ [ExitSuccess, ExitFailure 7] $ \status -> do
    let argument = case status of
          ExitSuccess -> "--shutdown-fixture-success"
          ExitFailure _ -> "--shutdown-fixture-failure"
    temporary <- getTemporaryDirectory
    bracket (mkdtemp (temporary </> "checkpoint-receipt-")) removePathForcibly $ \directory -> do
      let manifest = "{\"snapshot\":\"fixture-state\"}"
      B.writeFile (directory </> "manifest.json") manifest
      (emulator, started, ()) <- startEmulator executable directory [argument] (\_ -> pure (Nothing, ()))
      check "start receipt binds the retained snapshot manifest bytes"
        (get "snapshot_manifest_sha256" (startRecord started) == String (T.pack (sha256Hex (sha256 manifest))))
      shutdown status emulator
  where
    shutdown status emulator = do
      first <- try (stopEmulator emulator) :: IO (Either IOException ())
      second <- try (stopEmulator emulator) :: IO (Either IOException ())
      case status of
        ExitSuccess -> check "stopping an already stopped bridge succeeds" (not (isLeft first) && not (isLeft second))
        ExitFailure _ -> check "stopping a failed bridge retains its failure" (isLeft first && isLeft second)


data TraceReplyFixture = BoundedTraceReply | SuffixTraceReply | ShortTraceReply deriving (Eq, Show, Read)

tracePageFixture :: TraceReplyFixture -> IO ()
tracePageFixture mode = do
  let row index = object ["site" .= ("fixture" :: T.Text), "core" .= (0 :: Int), "instructions" .= index,
        "registers" .= object [key .= ("0x00000000" :: T.Text) | key <- ["r0", "r1", "r2", "r3"]]]
      reply indices = fixtureSend (object ["ok" .= True, "count" .= (4 :: Int), "hits" .= map row (indices :: [Int])])
  fixtureSend (object ["ok" .= True, "event" .= ("start-options" :: T.Text), "installed" .= ([] :: [Value])])
  fixtureCommand "start"
  fixtureSend (object ["ok" .= True, "event" .= ("ready" :: T.Text), "checkpoint" .= object ["start" .= ("cold" :: T.Text)]])
  fixtureCommand "trace-hits"
  reply (case mode of BoundedTraceReply -> [1]; SuffixTraceReply -> [1..4]; ShortTraceReply -> [1,2])
  unless (mode == ShortTraceReply) $ do
    fixtureCommand "trace-hits"
    reply (case mode of SuffixTraceReply -> [2..4]; _ -> [2])
  fixtureCommand "finish"
  fixtureSend (object ["ok" .= True])

tracePageTests :: IO ()
tracePageTests = do
  executable <- getExecutablePath
  forM_ [BoundedTraceReply, SuffixTraceReply, ShortTraceReply] $ \mode -> do
    (emulator, _, ()) <- startEmulator executable "." ["--trace-page-fixture", show mode] (\_ -> pure (Nothing, ()))
    count <- try (emulatorTraceHitTotal emulator) :: IO (Either IOException Int)
    case mode of
      ShortTraceReply -> check "incomplete suffix is refused" (isLeft count)
      _ -> do
        check "bounded and retained suffix replies preserve the count" (count == Right 4)
        page <- emulatorTraceHitPage emulator (TraceHitCursor 1) (TraceHitLimit 1)
        check "bounded and retained suffix replies expose the requested page"
          (tracePageCount page == 4 && tracePageCursor page == TraceHitCursor 1 && map traceInstructions (tracePageHits page) == [2])
        reread <- try (emulatorTraceHitPage emulator (TraceHitCursor 0) (TraceHitLimit 1)) :: IO (Either IOException TraceHitPage)
        check "a cursor below an acknowledged one is refused without a request" (isLeft reread)
    stopEmulator emulator

data WatchSpoolFixture = ChunkedWatch | TruncatedWatch | MalformedWatch | UnsolicitedWatch
  deriving (Eq, Show, Read)

watchSpoolPrefix :: B.ByteString
watchSpoolPrefix = "{\"ok\":true,\"records\":["

watchSpoolRow :: B.ByteString
watchSpoolRow = "{\"raw\":\"" <> B.replicate 1031 120 <> "\195\169\",\"tick\":18446744073709551615}"

fixtureSend :: Value -> IO ()
fixtureSend value = BL.hPut stdout (encode value <> "\n") >> hFlush stdout

fixtureCommand :: T.Text -> IO ()
fixtureCommand expected = do
  line <- C.hGetLine stdin
  check "fixture receives expected synchronous request" $
    case eitherDecode (BL.fromStrict line) of
      Right value -> get "command" value == String expected
      Left _ -> False

watchSpoolFixture :: String -> IO ()
watchSpoolFixture argument = do
  let mode = read argument :: WatchSpoolFixture
      chunk bytes = B.hPut stdout bytes >> hFlush stdout
  fixtureSend (object ["ok" .= True, "event" .= ("start-options" :: T.Text), "installed" .= ([] :: [Value])])
  fixtureCommand "start"
  fixtureSend (object ["ok" .= True, "event" .= ("ready" :: T.Text), "checkpoint" .= object ["start" .= ("cold" :: T.Text)]])
  fixtureCommand "watch-state"
  case mode of
    ChunkedWatch -> do
      chunk watchSpoolPrefix
      forM_ [1..8192 :: Int] $ \index -> do
        unless (index == 1) (chunk ",")
        let (first, lastBytes) = B.splitAt 1040 watchSpoolRow
        chunk first
        chunk lastBytes
      chunk "]}\r"
      chunk "\n"
    TruncatedWatch -> chunk (watchSpoolPrefix <> watchSpoolRow) >> exitSuccessFixture
    MalformedWatch -> chunk "{not-json}\n"
    UnsolicitedWatch -> chunk "{\"ok\":true}\nunsolicited"
  if mode == UnsolicitedWatch
    then fixtureCommand "finish"
    else do
      fixtureCommand "watch-state"
      fixtureSend (object ["ok" .= True, "summary" .= ("after-spool" :: T.Text)])
      fixtureCommand "watch-end"
      fixtureSend (object ["ok" .= True, "enabled" .= False])
      fixtureCommand "finish"
  fixtureSend (object ["ok" .= True])
  where
    exitSuccessFixture = exitWith ExitSuccess

watchSpoolTests :: IO ()
watchSpoolTests = do
  executable <- getExecutablePath
  temporary <- getTemporaryDirectory
  bracket (mkdtemp (temporary </> "watch-spool-")) removePathForcibly $ \directory ->
    forM_ [ChunkedWatch, TruncatedWatch, MalformedWatch, UnsolicitedWatch] $ \mode -> do
      let artifact = directory </> show mode
      (emulator, _, ()) <- startEmulator executable "." ["--watch-spool-fixture", show mode] (\_ -> pure (Nothing, ()))
      -- Refused output paths must not send a watch-state request.
      B.writeFile artifact "existing"
      existing <- try (emulatorWatchStateToFile emulator artifact) :: IO (Either IOException ())
      check "watch spool refuses existing artifact" (isLeft existing)
      preserved <- B.readFile artifact
      check "watch spool preserves existing artifact" (preserved == "existing")
      let symlink = artifact ++ ".link"
      createSymbolicLink artifact symlink
      linked <- try (emulatorWatchStateToFile emulator symlink) :: IO (Either IOException ())
      check "watch spool refuses symlink artifact" (isLeft linked)
      let output = artifact ++ ".reply"
      outcome <- try (emulatorWatchStateToFile emulator output) :: IO (Either IOException ())
      status <- getFileStatus output
      check "watch artifact is private regular file" (isRegularFile status && fileMode status .&. 0o777 == 0o600)
      case mode of
        ChunkedWatch -> do
          check "large chunked watch reply succeeds" (not (isLeft outcome))
          withBinaryFile output ReadMode $ \handle -> do
            let expect bytes = B.hGet handle (B.length bytes) >>= check "watch artifact retains exact reply bytes" . (== bytes)
            expect watchSpoolPrefix
            forM_ [1..8192 :: Int] $ \index -> do
              unless (index == 1) (expect ",")
              expect watchSpoolRow
            expect "]}\r"
            hIsEOF handle >>= check "watch artifact excludes consumed LF"
        TruncatedWatch -> do
          check "unterminated watch reply refuses" (isLeft outcome)
          bytes <- B.readFile output
          check "truncated watch artifact retains partial bytes" (bytes == watchSpoolPrefix <> watchSpoolRow)
        MalformedWatch -> do
          check "transport preserves complete malformed reply for consumer" (not (isLeft outcome))
          bytes <- B.readFile output
          check "malformed artifact retains exact bytes" (bytes == "{not-json}")
        UnsolicitedWatch -> do
          check "unsolicited reply suffix refuses" (isLeft outcome)
          bytes <- B.readFile output
          check "unsolicited bytes remain in failed artifact" (bytes == "{\"ok\":true}unsolicited")
      unless (mode == TruncatedWatch || mode == UnsolicitedWatch) $ do
        summary <- emulatorWatchStateRaw emulator
        check "summary RPC framing survives streamed reply" (get "summary" summary == String "after-spool")
        ended <- emulatorWatchEnd emulator
        check "end RPC framing survives streamed reply" (get "enabled" ended == Bool False)
      _ <- try (stopEmulator emulator) :: IO (Either IOException ())
      pure ()

runTests :: Maybe Catalogue.OwnedUnionCatalogueInputs -> [String] -> IO ()
runTests ownedInputs arguments = do
  shutdownTests
  watchSpoolTests
  tracePageTests
  let diagnosticSource = object
        [ "kind" .= String "retained", "start" .= (0x01100000 :: Word32)
        , "path" .= String "retained.bin", "sha256" .= T.replicate 64 "0" ]
      diagnosticEntries =
        [ object ["kind" .= String kind, "address" .= address, "frame_depth" .= depth]
        | (kind, address, depth) <- [("tree", 0x01164e1c, 556), ("picker", 0x01163f2c, 636), ("pane", 0x011662a0, 452)] :: [(T.Text, Word32, Word32)] ]
      diagnosticConfig = object
        [ "version" .= (1 :: Word32), "role" .= String "owned"
        , "sources" .= [diagnosticSource], "entries" .= diagnosticEntries
        , "returns" .= ([0x01167a60, 0x01168ce4, 0x0116c588, 0x01158184] :: [Word32])
        , "retained_services" .= ([] :: [Word32]) ]
      decodeDiagnostic value = eitherDecode (encode value) :: Either String RenderStackDiagnosticConfig
  parsedDiagnostic <- either error pure (decodeDiagnostic diagnosticConfig)
  check "diagnostic request preserves the source-bound configuration"
    (renderStackDiagnosticBeginJson parsedDiagnostic == set "command" (String "render-stack-diagnostic-begin") diagnosticConfig)
  forM_ [ set "version" (Number 2) diagnosticConfig, set "role" (String "other") diagnosticConfig
        , set "sources" (array []) diagnosticConfig
        , set "sources" (array (replicate 129 diagnosticSource)) diagnosticConfig
        , set "sources" (array [set "sha256" (String (T.replicate 64 "A")) diagnosticSource]) diagnosticConfig
        , set "sources" (array [set "start" (Number 3) diagnosticSource]) diagnosticConfig
        , set "entries" (array (concat (replicate 3 (take 1 diagnosticEntries)))) diagnosticConfig
        , set "entries" (array (drop 1 diagnosticEntries)) diagnosticConfig
        , set "returns" (array []) diagnosticConfig, set "extra" Null diagnosticConfig ] $ \invalid ->
    check "malformed diagnostic configuration refuses" (isLeft (decodeDiagnostic invalid))
  let diagnosticBegin = object ["version" .= (2 :: Word32), "diagnostic_only" .= True, "active" .= True]
  check "native diagnostic begin acknowledgement is distinct from its terminal report"
    (checkRenderStackDiagnosticBegin diagnosticBegin == Right () && isLeft (checkRenderStackDiagnosticReport parsedDiagnostic (StackAddress 0xa4be00) diagnosticBegin))
  forM_ [set "active" (Bool False) diagnosticBegin, set "version" (Number 1) diagnosticBegin
        , set "diagnostic_only" (Bool False) diagnosticBegin, set "ok" (Bool False) diagnosticBegin] $ \invalid ->
    check "refused diagnostic activation fails" (isLeft (checkRenderStackDiagnosticBegin invalid))
  let diagnosticReport = object
        [ "version" .= (2 :: Word32), "diagnostic_only" .= True, "scope" .= String "installed-before-unload"
        , "whole_route_stack_minimum_proven" .= False, "coverage" .= String "continuous"
        , "failure" .= Null, "active_invocations" .= (0 :: Word32), "incomplete_intervals" .= False, "finished" .= True
        , "role" .= String "owned", "start" .= object ["instructions" .= (8 :: Word32), "tick" .= (10 :: Word32)]
        , "end" .= object ["instructions" .= (12 :: Word32), "tick" .= (20 :: Word32)]
        , "sources" .= [diagnosticSource], "invocations" .= ([] :: [Value])
        , "retained_service_coverage" .= String "partial-observed-source-transitions"
        , "retained_service_spans_informational" .= True
        , "transition_encoding" .= String "pair-stride-v1"
        , "transition_storage" .= object ["per_invocation_limit" .= (4096 :: Word32)
            , "aggregate_limit" .= (65536 :: Word32),"retained_entries" .= (0 :: Word32)
            , "allocated_entries" .= (65536 :: Word32),"logical_transitions" .= (0 :: Word32)]
        , "performance" .= object ["active_instructions" .= (0 :: Word32)
            , "invocation_count" .= (0 :: Word32), "hook_transitions" .= (0 :: Word32)] ]
  check "finished invocation measurement remains explicitly diagnostic"
    (checkRenderStackDiagnosticReport parsedDiagnostic (StackAddress 0xa4be00) diagnosticReport == Right ())
  forM_ [ set "coverage" (String "refused") diagnosticReport, set "failure" (String "overflow") diagnosticReport
        , set "active_invocations" (Number 1) diagnosticReport, set "scope" (String "whole-route") diagnosticReport
        , set "whole_route_stack_minimum_proven" (Bool True) diagnosticReport
        , set "finished" (Bool False) diagnosticReport, set "incomplete_intervals" (Bool True) diagnosticReport
        , set "role" (String "stock") diagnosticReport, set "start" Null diagnosticReport, set "end" Null diagnosticReport
        , set "end" (object ["instructions" .= (7 :: Word32), "tick" .= (20 :: Word32)]) diagnosticReport
        , set "end" (object ["instructions" .= (12 :: Word32), "tick" .= (9 :: Word32)]) diagnosticReport
        , set "diagnostic_only" (Bool False) diagnosticReport
        , set "invocations" Null diagnosticReport, set "sources" (array []) diagnosticReport
        , set "performance" (object ["active_instructions" .= (0 :: Word32)
            , "invocation_count" .= (1 :: Word32), "hook_transitions" .= (0 :: Word32)]) diagnosticReport ] $ \invalid ->
    check "refused unfinished or overclaimed diagnostic report fails" (isLeft (checkRenderStackDiagnosticReport parsedDiagnostic (StackAddress 0xa4be00) invalid))
  let actual = observe [modalArrayRange]
        [ cpu 0 0x4146777a 0x0146777a 2 1
        , cpu 1 0x0146761e 0x0146761e 2 2
        , transfer "host-write" 0x01467588 2
        , transfer "model-bus-write" 0x014676e3 2
        ]
  report <- either (error . ("valid writer observation: " ++)) pure actual
  let writes = arrayWrites report
  check "all four array write operations retained" (length writes == 4)
  check "physical alias identifies event75" $ case writes of
    first : _ -> writeSource first == CpuWriter Core0 (watchAddress 0x10000)
      && map writtenArray (writeIntersections first) == [ModalEvents]
      && map (controllerIndexValue . firstController) (writeIntersections first) == [75]
      && map (controllerIndexValue . lastController) (writeIntersections first) == [75]
    _ -> False
  check "second core has its own writer attribution" $ case writes of
    _ : second : _ -> writeSource second == CpuWriter Core1 (watchAddress 0x10004)
      && map writtenArray (writeIntersections second) == [ModalStates]
      && map (controllerIndexValue . firstController) (writeIntersections second) == [75]
    _ -> False
  check "host writer remains unattributed to a CPU" $ case writes of
    _ : _ : host : _ -> writeSource host == HostWriter
    _ -> False
  check "boundary crossing names both arrays without inventing a CPU" $ case writes of
    [_, _, _, bus] -> writeSource bus == ModelBusWriter
      && map writtenArray (writeIntersections bus) == [ModalStates, ModalEvents]
      && map (controllerIndexValue . firstController) (writeIntersections bus) == [173, 0]
      && map (controllerIndexValue . lastController) (writeIntersections bus) == [173, 0]
    _ -> False
  empty <- either error pure (observe [modalArrayRange] [])
  check "complete empty observation remains empty" (null (arrayWrites empty))
  outside <- either error pure (observe [range 0x01467584 0x01467840]
    [cpu 0 0x01467584 0x01467584 2 1])
  check "an extra watched writer outside the arrays is not an array writer" (null (arrayWrites outside))
  partial <- either error pure (observe [range 0x01467584 0x01467844]
    [cpu 0 0x01467587 0x01467587 2 1, cpu 0 0x0146783f 0x0146783f 2 2])
  check "partial first and last cells remain bounded" $
    map (map (controllerIndexValue . firstController) . writeIntersections) (arrayWrites partial) == [[0], [173]]
  check "missing first byte of state coverage refuses" (isLeft (observe [range 0x01467589 0x01467840] []))
  check "gap between arrays refuses" (isLeft (observe [range 0x01467588 0x014676e4, range 0x014676e5 0x01467840] []))
  split <- either error pure (observe [range 0x01467588 0x014676e4, range 0x014676e4 0x01467840] [])
  check "separate complete state and event classes are accepted" (null (arrayWrites split))
  check "undeclared source class refuses" (isLeft (observe [modalArrayRange]
    [object ["source" .= ("unknown-write" :: String)]]))
  let classification = get "observer_write_classification" (arrayWriteReportJson report)
  check "legitimate writes retain strict classification without refusing the audit" $
    get "cpu_writes" classification == Number 2 && get "host_writes" classification == Number 1
      && get "model_bus_writes" classification == Number 1
      && get "kind" (get "first_violation" classification) == String "strict-protected-write"
  let (ack, state) = writerEnvelope []
      small = either error id (watchLimit 1)
      invalidObservers =
        [ ("disabled acknowledgement", set "armed" (Bool False) ack, state)
        , ("disabled observation", ack, set "enabled" (Bool False) state)
        , ("overflow violation", ack, set "violation" (String "record-limit") state)
        , ("non-fixed view", ack, set "views" (String "live") state)
        , ("missing classes", ack, set "classes" Null state)
        , ("extra observer key", ack, set "extra" Null state)
        , ("CPU attribution overflow", ack, set "records" (get "records" (snd (writerEnvelope [set "pc" (Number 4294967296) (cpu 0 0x01467588 0x01467588 2 1)]))) state)
        , ("counter regression", ack, snd (writerEnvelope [cpu 0 0x01467588 0x01467588 2 2, cpu 1 0x01467588 0x01467588 2 1]))
        , ("wrong physical coverage", ack, snd (writerEnvelope [cpu 0 0x41467588 0x01467580 2 1]))
        ]
  mapM_ (\(label, acknowledgement, observation) ->
    check ("writer audit refuses " ++ label) (isLeft (auditEnvelope limit acknowledgement observation))) invalidObservers
  check "writer record overflow refuses" (isLeft (auditEnvelope small ack
    (snd (writerEnvelope [cpu 0 0x01467588 0x01467588 2 1, cpu 1 0x01467588 0x01467588 2 2]))))
  permitTests
  scopedRouteTests
  rpcTests
  frameBoundsTests
  scopedSourceTests
  observerConfigurationTests
  lifetimeTests
  runtimeBindingTests ownedInputs
  ownedSettingsWriterTests
  mapM_ legacyReceiptBindingTests arguments
  putStrLn "modal array writer observations passed"

ownedSettingsWriterTests :: IO ()
ownedSettingsWriterTests = do
  let text = runtimeTextFixture
      stores = [("xm1_storage_store8",0x10050,16,1,0x12),("xm1_storage_store16",0x10060,16,1,0x12)]
      withStores = runtimeElfFixture text (runtimeSymbolsFixture ++ stores)
      replace name row = runtimeElfFixture text
        (row : filter (\(existing,_,_,_,_) -> existing /= name) (runtimeSymbolsFixture ++ stores))
  check "the owned image's storage store functions are its settings writers" $
    fmap (map watchRangeBounds) (ownedSettingsWriters withStores) == Right [(0x10050,0x10060),(0x10060,0x10070)]
  check "an image without a storage store function has no settings writers"
    (isLeft (ownedSettingsWriters (runtimeElfFixture text runtimeSymbolsFixture)))
  check "a storage store symbol of two bytes refuses"
    (isLeft (ownedSettingsWriters (replace "xm1_storage_store8" ("xm1_storage_store8",0x10050,2,1,0x12))))
  check "a storage store outside the executable section refuses"
    (isLeft (ownedSettingsWriters (replace "xm1_storage_store8" ("xm1_storage_store8",0x10100,16,3,0x12))))
  check "a storage store object symbol refuses"
    (isLeft (ownedSettingsWriters (replace "xm1_storage_store8" ("xm1_storage_store8",0x10050,16,1,0x11))))

legacyReceiptBindingTests :: FilePath -> IO ()
legacyReceiptBindingTests path = do
  document <- eitherDecode . BL.fromStrict <$> B.readFile path >>= either error pure
  check ("saved receipt manifest is untagged: " ++ path) (get "bank_variant" document == Null)
  manifest <- Ram.readRamPushManifest path
  check ("saved receipt retains legacy engine identity: " ++ path)
    (Ram.manifestBankVariant manifest == Just Layout.modalEngineBankVariant)
  elf <- B.readFile (takeDirectory path </> "kernel.elf")
  _ <- either error pure (bindModalRuntimeSource stockSettingsWriters manifest elf)
  putStrLn ("legacy receipt runtime binding passed: " ++ path)

frameBoundsTests :: IO ()
frameBoundsTests = do
  let bound = either error id (modalLimit 65536)
      countsWith key value = set "counts" (set key (Number value) (set "observations" (Number value) permitCounts)) permitEnvelope
  check "per-core frame depth above 32 refuses" (isLeft (parseModalReport bound (countsWith "peak_core_depth" 33)))
  check "aggregate active frames above 64 refuses" (isLeft (parseModalReport bound (countsWith "active_frames" 65)))

syntheticModalText :: B.ByteString
syntheticModalText = B.replicate 128 0

syntheticModalElf :: Word32 -> B.ByteString
syntheticModalElf textFlags = syntheticModalElfWithSections textFlags [1,1,1,1]

syntheticModalElfWithSections :: Word32 -> [Word32] -> B.ByteString
syntheticModalElfWithSections = syntheticModalElfWith 56

-- | Bound modal text at 0x10000: the entry of `entryBytes`, then the dispatcher, prehook and call helpers.
syntheticModalElfWith :: Word32 -> Word32 -> [Word32] -> B.ByteString
syntheticModalElfWith = syntheticModalElfFrom syntheticModalText []

-- | 'syntheticModalElfWith' over TEXT with EXTRA (name, address, size, info) symbols in the text section.
syntheticModalElfFrom :: B.ByteString -> [(B.ByteString, Word32, Word32, Word8)] -> Word32 -> Word32 -> [Word32] -> B.ByteString
syntheticModalElfFrom text extra entryBytes textFlags symbolSections = header <> text <> symbols <> names <> sectionNames <> padding <> sections
 where
  fields = [("rb_modal_entry", 0x10000, entryBytes, 0x12, entrySection) | entrySection <- take 1 symbolSections]
    ++ [(name, address, size, 0x12, functionSection) | ((name, address, size), functionSection) <- zip
      [("rb_modal_dispatch", 0x10000 + entryBytes, 32), ("rb_modal_call_prehook", 0x10020 + entryBytes, 16),
       ("rb_modal_call", 0x10030 + entryBytes, 20)] (drop 1 symbolSections)]
    ++ [(name, address, size, info, 1) | (name, address, size, info) <- extra] :: [(B.ByteString, Word32, Word32, Word8, Word32)]
  nameOffsets = scanl (+) 1 [fromIntegral (B.length name + 1) | (name, _, _, _, _) <- fields]
  names = B.singleton 0 <> B.concat [name <> B.singleton 0 | (name, _, _, _, _) <- fields]
  symbols = B.replicate 16 0 <> B.concat
    [ word 4 nameOffset <> word 4 address <> word 4 size <> B.pack [info, 0] <> word 2 symbolSection
    | (nameOffset, (_, address, size, info, symbolSection)) <- zip nameOffsets fields ]
  sectionNames = "\0.text\0.symtab\0.strtab\0.shstrtab\0"
  symbolOffset = 52 + B.length text
  namesOffset = symbolOffset + B.length symbols
  sectionNamesOffset = namesOffset + B.length names
  sectionOffset = (sectionNamesOffset + B.length sectionNames + 3) `div` 4 * 4
  padding = B.replicate (sectionOffset - sectionNamesOffset - B.length sectionNames) 0
  header = B.pack [0x7f, 0x45, 0x4c, 0x46, 1, 1, 1] <> B.replicate 9 0
    <> word 2 2 <> word 2 40 <> word 4 1 <> word 4 0x10000 <> word 4 0
    <> word 4 (fromIntegral sectionOffset) <> word 4 0
    <> word 2 52 <> word 2 32 <> word 2 0 <> word 2 40 <> word 2 5 <> word 2 4
  section values = B.concat (map (word 4) values)
  sections = B.replicate 40 0
    <> section [1, 1, textFlags, 0x10000, 52, fromIntegral (B.length text), 0, 0, 4, 0]
    <> section [7, 2, 0, 0, fromIntegral symbolOffset, fromIntegral (B.length symbols), 3, 1, 4, 16]
    <> section [15, 3, 0, 0, fromIntegral namesOffset, fromIntegral (B.length names), 0, 0, 1, 0]
    <> section [23, 3, 0, 0, fromIntegral sectionNamesOffset, fromIntegral (B.length sectionNames), 0, 0, 1, 0]
  word :: Int -> Word32 -> B.ByteString
  word bytes value = B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. bytes - 1]]

littleEndian :: Word32 -> B.ByteString
littleEndian value = B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. 3 :: Int]]

syntheticScopeMetadata :: B.ByteString -> B.ByteString -> Value
syntheticScopeMetadata runtime elf = object
  [ "schema" .= (1 :: Int), "global_admission" .= False, "controller" .= (75 :: Int)
  , "stock_entry" .= ("0x00bfb028" :: String), "stock_resume" .= ("0x00bfb02c" :: String)
  , "runtime_sha256" .= sha256Hex (sha256 runtime)
  , "bound_elf" .= syntheticBoundElf 56 elf
  ]

syntheticGlobalScopeMetadata :: Word32 -> B.ByteString -> B.ByteString -> Value
syntheticGlobalScopeMetadata entryBytes runtime elf = object
  [ "schema" .= (1 :: Int), "global_admission" .= True, "machines" .= (174 :: Int)
  , "stock_entry" .= ("0x00bfb028" :: String)
  , "runtime_sha256" .= sha256Hex (sha256 runtime)
  , "bound_elf" .= syntheticBoundElf entryBytes elf
  ]

syntheticBoundElf :: Word32 -> B.ByteString -> Value
syntheticBoundElf entryBytes elf = object ["sha256" .= sha256Hex (sha256 elf), "functions" .= object
  [ "rb_modal_entry" .= function 0x10000 entryBytes
  , "rb_modal_dispatch" .= function (0x10000 + entryBytes) 32
  , "rb_modal_call_prehook" .= function (0x10020 + entryBytes) 16
  , "rb_modal_call" .= function (0x10030 + entryBytes) 20 ]]
 where
  function :: Word32 -> Word32 -> Value
  function address size = object ["address" .= ("0x" ++ replicate (8 - length digits) '0' ++ digits), "size" .= size]
   where digits = showHex address ""

scopedSourceTests :: IO ()
scopedSourceTests = do
  let elf = syntheticModalElf 6
      runtime = syntheticModalText
      metadata = syntheticScopeMetadata runtime elf
      parse = parseScopedModalSource (watchAddress 0x10000)
  source <- either (error . ("synthetic bound modal source: " ++)) pure (parse runtime elf metadata)
  stock <- either error pure (modalStock (B.replicate 0xfc 0))
  request <- either error pure (scopedModalRequest stock permitLimit source)
  let requestJson = modalBeginRequestJson request
      pair low high = get "pair" (object ["pair" .= ([low, high] :: [Word32])])
  check "bound ELF extents configure the scoped request" $
    get "seam" requestJson == pair 0x10000 0x10038 && get "owned" requestJson == pair 0x10038 0x10058
      && get "owned_prehook" requestJson == Number 0x10058
  check "bound helper extents include instructions beyond their entries" $
    get "helpers" requestJson == array [pair 0x10058 0x10068, pair 0x10068 0x1007c]
      && get "helpers" (scopedModalSourceJson source) == get "helpers" requestJson
  check "linked instruction bytes come from bound ELF text" $
    get "start" (get "linked" requestJson) == Number 0x10000
      && get "bytes" (get "linked" requestJson) == get "bytes" (object ["bytes" .= B.unpack syntheticModalText])
  let changedRuntime = B.cons 1 (B.drop 1 runtime)
      changedElf = B.cons 1 (B.drop 1 elf)
      writableElf = syntheticModalElf 7
      undefinedPrehookElf = syntheticModalElfWithSections 6 [1,1,0,1]
      misboundCallElf = syntheticModalElfWithSections 6 [1,1,1,2]
      bound = get "bound_elf" metadata
      functions = get "functions" bound
      mismatchedFunction = set "bound_elf" (set "functions"
        (set "rb_modal_dispatch" (set "size" (Number 28) (get "rb_modal_dispatch" functions)) functions) bound) metadata
      malformed =
        [ ("stale runtime binding", changedRuntime, elf, metadata)
        , ("stale ELF binding", runtime, changedElf, metadata)
        , ("ELF text differs from rebound runtime", changedRuntime, elf, syntheticScopeMetadata changedRuntime elf)
        , ("writable linked text", runtime, writableElf, syntheticScopeMetadata runtime writableElf)
        , ("manifest function differs from ELF", runtime, elf, mismatchedFunction)
        , ("prehook helper truncated against ELF", runtime, elf, set "bound_elf" (set "functions"
            (set "rb_modal_call_prehook" (set "size" (Number 4) (get "rb_modal_call_prehook" functions)) functions) bound) metadata)
        , ("call helper truncated against ELF", runtime, elf, set "bound_elf" (set "functions"
            (set "rb_modal_call" (set "size" (Number 4) (get "rb_modal_call" functions)) functions) bound) metadata)
        , ("undefined prehook ELF symbol", runtime, undefinedPrehookElf, syntheticScopeMetadata runtime undefinedPrehookElf)
        , ("call helper symbol bound to nontext section", runtime, misboundCallElf, syntheticScopeMetadata runtime misboundCallElf)
        , ("global admission claim", runtime, elf, set "global_admission" (Bool True) metadata)
        , ("unknown metadata key", runtime, elf, set "extra" Null metadata)
        , ("malformed ELF with matching digest", runtime, changedElf, syntheticScopeMetadata runtime changedElf)
        ]
  mapM_ (\(label, runtimeBytes, elfBytes, description) ->
    check ("scoped source refuses " ++ label) (isLeft (parse runtimeBytes elfBytes description))) malformed
  check "linked text outside uploaded runtime refuses" $
    isLeft (parseScopedModalSource (watchAddress 0x20000) runtime elf metadata)
  let globalElf = syntheticModalElfWith 4 6 [1,1,1,1]
      globalMetadata = syntheticGlobalScopeMetadata 4 runtime globalElf
  global <- either (error . ("synthetic global modal source: " ++)) pure (parse runtime globalElf globalMetadata)
  globalRequest <- either error pure (scopedModalRequest stock permitLimit global)
  check "the global entry binds a 4-byte seam before the owned dispatcher" $
    get "seam" (modalBeginRequestJson globalRequest) == pair 0x10000 0x10004
      && get "owned" (modalBeginRequestJson globalRequest) == pair 0x10004 0x10024
      && get "global_admission" (scopedModalSourceJson global) == Bool True
  check "the scoped entry reports no global admission" (get "global_admission" (scopedModalSourceJson source) == Bool False)
  mapM_ (\(label, elfBytes, description) ->
    check ("global source refuses " ++ label) (isLeft (parse runtime elfBytes description)))
    [ ("a 56-byte entry", elf, syntheticGlobalScopeMetadata 56 runtime elf)
    , ("a 4-byte entry claimed as scoped", globalElf, set "bound_elf" (get "bound_elf" globalMetadata) metadata)
    , ("another machine count", globalElf, set "machines" (Number 173) globalMetadata)
    , ("a stock resume", globalElf, set "stock_resume" (String "0x00bfb02c") globalMetadata)
    , ("a controller", globalElf, set "controller" (Number 75) globalMetadata) ]
  let fixedWord :: Word32 -> Word32
      fixedWord entry = 0xea000000 + (fromInteger ((toInteger entry - 0x00bfb028 - 8) `div` 4) .&. 0x00ffffff)
  fixed <- either (error . ("fixed global modal source: " ++)) pure (bindFixedModalSource globalElf (fixedWord 0x10000))
  fixedRequest <- either error pure (scopedModalRequest stock permitLimit fixed)
  check "a fixed image binds its global entry, dispatcher and helpers at their linked addresses" $
    get "seam" (modalBeginRequestJson fixedRequest) == pair 0x10000 0x10004
      && get "owned" (modalBeginRequestJson fixedRequest) == pair 0x10004 0x10024
      && get "helpers" (modalBeginRequestJson fixedRequest) == array [pair 0x10024 0x10034, pair 0x10034 0x10048]
      && get "start" (get "linked" (modalBeginRequestJson fixedRequest)) == Number 0x10000
      && get "global_admission" (scopedModalSourceJson fixed) == Bool True
  scopedFixed <- either (error . ("fixed scoped modal source: " ++)) pure (bindFixedModalSource elf (fixedWord 0x10000))
  check "a fixed image's 56-byte entry binds the scoped form"
    (get "global_admission" (scopedModalSourceJson scopedFixed) == Bool False)
  mapM_ (\(label, elfBytes, word) -> check ("fixed source refuses " ++ label) (isLeft (bindFixedModalSource elfBytes word)))
    [ ("an entry word branching to the dispatcher", globalElf, fixedWord 0x10004)
    , ("the stock entry word", globalElf, 0xe92d4ff0)
    , ("writable modal text", syntheticModalElfWith 4 7 [1,1,1,1], fixedWord 0x10000)
    , ("a call helper outside the modal text section", syntheticModalElfWith 4 6 [1,1,1,2], fixedWord 0x10000)
    , ("an undefined prehook", syntheticModalElfWith 4 6 [1,1,0,1], fixedWord 0x10000) ]
  -- The fixed bank's terminal-gated entry (modal_runtime/src/takeover_terminal.S) at 0x10000: movw/movt r12 =
  -- rb_unit_terminal 0x00010070, ldr r12, [r12], cmp r12, #0, bne rb_unit_park 0x10060, b rb_modal_dispatch 0x10018.
  let gate = [0xe300c070, 0xe340c001, 0xe59cc000, 0xe35c0000, 0x1a000012, 0xeaffffff] :: [Word32]
      gateText instructions = B.concat (map littleEndian instructions) <> B.replicate (128 - 4 * length instructions) 0
      unitSymbols = [("rb_unit_park", 0x10060, 4, 0x12), ("rb_unit_terminal", 0x10070, 4, 0x11)]
      gatedElfWith instructions symbols = syntheticModalElfFrom (gateText instructions) symbols 24 6 [1,1,1,1]
      changed index instruction = take index gate ++ [instruction] ++ drop (index + 1) gate
  gated <- either (error . ("fixed terminal-gated modal source: " ++)) pure
    (bindFixedModalSource (gatedElfWith gate unitSymbols) (fixedWord 0x10000))
  gatedRequest <- either error pure (scopedModalRequest stock permitLimit gated)
  check "a fixed image's 24-byte terminal-gated entry binds the global form before the owned dispatcher" $
    get "seam" (modalBeginRequestJson gatedRequest) == pair 0x10000 0x10018
      && get "owned" (modalBeginRequestJson gatedRequest) == pair 0x10018 0x10038
      && get "global_admission" (scopedModalSourceJson gated) == Bool True
  check "the terminal-gated request round trips" (parseModalBeginRequest (modalBeginRequestJson gatedRequest) == Right gatedRequest)
  mapM_ (\(label, instructions, symbols) -> check ("fixed source refuses a 24-byte entry with " ++ label)
      (isLeft (bindFixedModalSource (gatedElfWith instructions symbols) (fixedWord 0x10000))))
    [ ("no instructions", replicate 6 0, unitSymbols)
    , ("movw of another word", changed 0 0xe300c074, unitSymbols)
    , ("movt into another register", changed 1 0xe340b001, unitSymbols)
    , ("an offset load", changed 2 0xe59cc004, unitSymbols)
    , ("a compare against 1", changed 3 0xe35c0001, unitSymbols)
    , ("beq for bne", changed 4 0x0a000012, unitSymbols)
    , ("bne past rb_unit_park", changed 4 0x1a000013, unitSymbols)
    , ("b to the prehook", changed 5 0xea000007, unitSymbols)
    , ("no rb_unit_park symbol", gate, drop 1 unitSymbols)
    , ("no rb_unit_terminal symbol", gate, take 1 unitSymbols) ]
  let gateScope instructions = do
        linked <- modalLinked (watchAddress 0x10000) (gateText instructions)
        modalScope linked (range 0x10000 0x10018) (range 0x10018 0x10038)
          (ModalHelpers (range 0x10038 0x10048) (range 0x10048 0x1005c)) (Just (watchAddress 0x10038))
  check "a 24-byte seam binds the terminal gate whose bne leaves the modal code" (not (isLeft (gateScope gate)))
  mapM_ (\(label, instructions) -> check ("a 24-byte seam refuses " ++ label) (isLeft (gateScope instructions)))
    [ ("no instructions", replicate 6 0)
    , ("an offset load", changed 2 0xe59cc004)
    , ("a compare against 1", changed 3 0xe35c0001)
    , ("a bne into the owned dispatcher", changed 4 0x1a000002)
    , ("a bne into the prehook", changed 4 0x1a00000a)
    , ("a b past the owned dispatcher", changed 5 0xea000000) ]

observerConfigurationTests :: IO ()
observerConfigurationTests = do
  let document = object ["schema" .= (1 :: Int), "before_unload" .= ([] :: [Value]), "after_unload" .= ([] :: [Value])]
      ranges = [["01467588", "01467840" :: String]]
      preserved = object ["kind" .= ("ram-byte-preservation" :: String), "ranges" .= ranges]
      configurations =
        [ ("legacy memory watch", set "protected_writes" (get "ranges" (object ["ranges" .= ranges])) document)
        , ("aggregate preservation", set "protected_memory" preserved document)
        , ("Fixed execution watch", set "forbidden_execution" (get "ranges" (object ["ranges" .= ranges])) document)
        , ("refusal control", set "expect" (String "refused") (set "protected_memory" preserved document))
        ]
      decode value = either (error . ("observer configuration fixture: " ++)) pure (decodeTrajectories (BL.toStrict (encode value)))
  clear <- decode document
  check "unprotected FILMSIM route permits independent modal observation" (checkModalObserverConfiguration clear == Right ())
  mapM_ (\(label, value) -> do
    configured <- decode value
    check ("modal observation refuses coexistence with " ++ label) (isLeft (checkModalObserverConfiguration configured))) configurations

array :: [Value] -> Value
array values = get "values" (object ["values" .= values])

completedReceipt :: Int -> Value
completedReceipt count = object
  [ "phase" .= ("ended" :: String), "publication_count" .= count, "forward_writes" .= count, "reverse_writes" .= count
  , "pending_stores" .= (0 :: Int), "install_core" .= (0 :: Int), "rollback_core" .= (1 :: Int)
  , "checked_resource_writes" .= (7 :: Int), "checked_identity_writes" .= (0 :: Int)
  , "checked_scheduler_writes" .= (10 :: Int), "checked_context_writes" .= (40 :: Int), "checked_vfp_owner_writes" .= (2 :: Int)
  , "audited_writes" .= (12 :: Int), "admitted_settings_writes" .= (0 :: Int), "admitted_reload_writes" .= (0 :: Int)
  , "failure" .= Null ]

healthyGuard :: Value
healthyGuard = object
  [ "hook_entries" .= (10 :: Int), "protected_entries" .= (8 :: Int), "accepted_entries" .= (8 :: Int)
  , "refused_entries" .= (0 :: Int), "failure" .= Null ]

taskEntry :: Value
taskEntry = object
  [ "core" .= (0 :: Int), "pc" .= (0x00bfb028 :: Word32), "instructions" .= (9000 :: Int)
  , "controller" .= (75 :: Int), "sp" .= (0x40030000 :: Word32), "lr" .= (0x00bfc000 :: Word32), "cpsr" .= (0x13 :: Int)
  , "identity" .= object ["kernel" .= ("primary" :: String), "id" .= (1 :: Int)
      , "node" .= (0x4005ff0c :: Word32), "creation" .= (0x4005beac :: Word32), "stack" .= ([0x30000,0x31000] :: [Word32])]
  , "fetch" .= object ["guest" .= (0x00bfb028 :: Word32), "physical" .= (0x00bfb028 :: Word32)
      , "bytes" .= ([0,0,0,0] :: [Int]), "core" .= (0 :: Int), "entry_progress" .= (123 :: Int), "byte_order" .= ("little" :: String)] ]

completedEnvelope :: Int -> Value
completedEnvelope count = set "watch" cacheOnlyWatchFixture (set "lifetime" (completedReceipt count) (set "physical_guard" healthyGuard
  (set "physical_fetch_coverage" (Bool True) (set "context_source_spans" (Number 16)
    (set "task_identity_verified" (Bool True) (set "task_entries" (array [taskEntry]) permitEnvelope))))))

cacheOnlyWatchFixture :: Value
cacheOnlyWatchFixture = withoutRecords (digested (set "fetch_attribution"
  (object ["sources" .= ([] :: [Value]), "ranges" .= ([[0x00bfb028,0x00bfb124]] :: [[Word32]])]) (snd (writerEnvelope []))))

-- | Adds the SDK row count; the digest is a fixed fixture value.
digested :: Value -> Value
digested value = set "records_sha256" (String fixtureRowDigest) (set "record_count" (Number (fromIntegral rows)) value)
 where
  rows = case get "records" value of
    Array entries -> length entries
    _ -> 0

fixtureRowDigest :: T.Text
fixtureRowDigest = "5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a5a"

withoutRecords :: Value -> Value
withoutRecords (Object fields) = Object (KM.delete "records" fields)
withoutRecords value = value

lifetimeTests :: IO ()
lifetimeTests = do
  check "fresh install with requested unload is admissible" (checkModalLifetimeRoute FreshModalInstall ModalUnloadRequested == Right ())
  check "installed checkpoint restore refuses" (isLeft (checkModalLifetimeRoute RestoredModalInstall ModalUnloadRequested))
  check "unrequested unload refuses" (isLeft (checkModalLifetimeRoute FreshModalInstall ModalUnloadOmitted))
  let counts = object ["observations" .= (4 :: Int), "entries" .= (2 :: Int), "owned_handoffs" .= (1 :: Int)
        , "fallback_handoffs" .= (1 :: Int), "returns" .= (2 :: Int), "active_frames" .= (0 :: Int), "peak_core_depth" .= (1 :: Int)]
      complete = set "counts" counts (set "captured_domains" (array [set "controller" (Number 75) domain])
        (set "policy" (String "scoped-owned75") (completedEnvelope 224)))
      changeReceipt key value = set "lifetime" (set key value (completedReceipt 224)) complete
      unfinished =
        [ ("prepared", changeReceipt "phase" (String "prepared"))
        , ("publishing", changeReceipt "phase" (String "publishing"))
        , ("installed", changeReceipt "phase" (String "installed"))
        , ("rolling rollback", changeReceipt "phase" (String "rolling_back"))
        , ("rollback stores without readback", changeReceipt "phase" (String "rollback_stored"))
        , ("verified but not ended", changeReceipt "phase" (String "rollback_verified"))
        , ("partial install", changeReceipt "forward_writes" (Number 223))
        , ("extra install", changeReceipt "forward_writes" (Number 225))
        , ("partial rollback", changeReceipt "reverse_writes" (Number 223))
        , ("wrong source count", changeReceipt "publication_count" (Number 223))
        , ("pending CPU store", changeReceipt "pending_stores" (Number 1))
        , ("unbound installer core", changeReceipt "install_core" Null)
        , ("unbound rollback core", changeReceipt "rollback_core" Null)
        , ("no task samples", set "task_entries" (array []) complete)
        , ("no physical observer", set "physical_guard" Null complete)
        , ("no protected instruction entries", set "physical_guard"
            (object ["hook_entries" .= (0 :: Int), "protected_entries" .= (0 :: Int), "accepted_entries" .= (0 :: Int)
              , "refused_entries" .= (0 :: Int), "failure" .= Null]) complete)
        , ("missing raw lifetime watch", set "watch" Null complete)
        , ("unverified task", set "task_identity_verified" (Bool False) complete)
        , ("unverified context sources", set "context_source_spans" (Number 0) complete)
        , ("missing context span", set "context_source_spans" (Number 15) complete)
        , ("extra task sample", set "task_entries" (array [taskEntry,taskEntry]) complete)
        , ("wrong task namespace", set "task_entries" (array [set "identity" (set "kernel" (String "secondary") (get "identity" taskEntry)) taskEntry]) complete)
        , ("wrong task ID", set "task_entries" (array [set "identity" (set "id" (Number 2) (get "identity" taskEntry)) taskEntry]) complete)
        , ("IRQ masked task", set "task_entries" (array [set "cpsr" (Number 0x93) taskEntry]) complete)
        , ("Jazelle task", set "task_entries" (array [set "cpsr" (Number 0x1000013) taskEntry]) complete)
        , ("stack outside extent", set "task_entries" (array [set "sp" (Number 0x40031004) taskEntry]) complete)
        , ("fetch on wrong core", set "task_entries" (array [set "fetch" (set "core" (Number 1) (get "fetch" taskEntry)) taskEntry]) complete)
        , ("fetch alias", set "task_entries" (array [set "fetch" (set "guest" (Number 0x40bfb028) (get "fetch" taskEntry)) taskEntry]) complete)
        , ("short fetch", set "task_entries" (array [set "fetch" (set "bytes" (array [Number 0]) (get "fetch" taskEntry)) taskEntry]) complete)
        ]
  parsed <- either error pure (parseModalReport permitLimit complete)
  check "completed source-bound scoped lifetime is admitted" (checkScopedModalRoute parsed == Right () && modalLifetimeCoverage parsed)
  check "lifetime report preserves every typed field" (modalReportJson parsed == complete)
  mapM_ (\(label, value) -> check ("lifetime refuses " ++ label)
    (either (const True) (isLeft . checkScopedModalRoute) (parseModalReport permitLimit value))) unfinished
  check "unknown lifetime phase refuses" (isLeft (parseModalReport permitLimit (changeReceipt "phase" (String "complete"))))
  check "unknown lifetime failure refuses" (isLeft (parseModalReport permitLimit (changeReceipt "failure" (object ["kind" .= ("other" :: String)]))))
  let failed = set "physical_fetch_coverage" (Bool False) (set "task_identity_verified" (Bool False)
        (changeReceipt "failure" (object ["kind" .= ("wrong_order" :: String)])))
  failedReport <- either error pure (parseModalReport permitLimit failed)
  check "sticky typed failure remains evidence" (modalReportJson failedReport == failed && not (modalLifetimeCoverage failedReport))
  let awaiting = set "enabled" (Bool True) (set "counts" (set "owned_handoffs" (Number 0) counts) complete)
  active <- either error pure (parseModalReport permitLimit awaiting)
  check "active owned entry may await handoff but does not qualify" (not (modalLifetimeCoverage active))
  let (ack, state) = writerEnvelope []
      extension = object ["sources" .= ([] :: [Value]), "ranges" .= ([[0x00bfb028,0x00bfb124]] :: [[Word32]])]
      cacheOnly = digested . set "fetch_attribution" extension
  check "cache-only raw watch projects to the FixedWatch parser" $
    either (const False) (const True) (parseModalLifetimeWatchAck (cacheOnly ack))
      && either (const False) (const True) (parseModalLifetimeWatch limit (cacheOnly state))
  check "cache-only watch rejects attributed data sources" (isLeft (parseModalLifetimeWatch limit
    (set "fetch_attribution" (set "sources" (array [String "cpu-write"]) extension) state)))
  check "cache-only watch rejects unknown extension keys" (isLeft (parseModalLifetimeWatch limit
    (set "fetch_attribution" (set "extra" Null extension) state)))
  check "projection retains strict unknown-field refusal" (isLeft (parseModalLifetimeWatch limit (set "extra" Null (cacheOnly state))))
  let manyRows = [cpu 0 0x01467588 0x01467588 2 clock | clock <- [1 .. 65537]]
      longState = cacheOnly (snd (writerEnvelope manyRows))
      intervalBound = either error id (watchLimit 65536)
  check "continuous writer history is independent of the modal observation bound" $
    isLeft (parseModalLifetimeWatch intervalBound longState)
      && either (const False) (const True) (parseModalLifetimeWatch modalLifetimeWriterLimit longState)
  check "watch row count must match its rows" $
    isLeft (parseModalLifetimeWatch limit (set "record_count" (Number 1) (cacheOnly state)))
  check "report watch summary requires the SDK row digest" $
    isLeft (parseModalReport permitLimit (set "watch" (case cacheOnlyWatchFixture of
      Object fields -> Object (KM.delete "records_sha256" fields); other -> other) complete))
  check "report watch summary refuses embedded rows" $
    isLeft (parseModalReport permitLimit (set "watch" (digested (cacheOnly state)) complete))

runtimeTextFixture :: B.ByteString
runtimeTextFixture = B.replicate 0x24 0 <> wordBytes 0xe5813000 <> B.replicate 0x1c 0
  <> wordBytes 0xe5813000 <> B.replicate 0x38 0

wordBytes :: Word32 -> B.ByteString
wordBytes value = B.pack [fromIntegral (value `shiftR` (8 * index)) | index <- [0 .. 3 :: Int]]

runtimeSymbolsFixture :: [(B.ByteString, Word32, Word32, Word32, Word32)]
runtimeSymbolsFixture =
  [ ("ram_push_install",0x10000,16,1,0x12), ("ram_push_rollback",0x10010,16,1,0x12)
  , ("store_new_words",0x10020,16,1,0x12), ("restore_old_words",0x10040,16,1,0x12)
  , ("rb_resident",0x10100,1024,3,0x11) ]

runtimeElfFixture :: B.ByteString -> [(B.ByteString, Word32, Word32, Word32, Word32)] -> B.ByteString
runtimeElfFixture text fields = header <> text <> readonly <> symbols <> names <> sectionNames <> padding <> sections
 where
  readonly = B.pack [1 .. 16]
  nameOffsets = scanl (+) 1 [fromIntegral (B.length name + 1) | (name, _, _, _, _) <- fields]
  names = B.singleton 0 <> B.concat [name <> B.singleton 0 | (name, _, _, _, _) <- fields]
  symbols = B.replicate 16 0 <> B.concat
    [ word 4 nameOffset <> word 4 address <> word 4 size <> B.pack [fromIntegral kind,0] <> word 2 sectionIndex
    | (nameOffset, (_,address,size,sectionIndex,kind)) <- zip nameOffsets fields ]
  sectionNames = "\0.text\0.rodata\0.bss\0.symtab\0.strtab\0.shstrtab\0"
  symbolOffset = 52 + B.length text + B.length readonly
  namesOffset = symbolOffset + B.length symbols
  sectionNamesOffset = namesOffset + B.length names
  sectionOffset = (sectionNamesOffset + B.length sectionNames + 3) `div` 4 * 4
  padding = B.replicate (sectionOffset - sectionNamesOffset - B.length sectionNames) 0
  header = B.pack [0x7f,0x45,0x4c,0x46,1,1,1] <> B.replicate 9 0
    <> word 2 2 <> word 2 40 <> word 4 1 <> word 4 0x10000 <> word 4 0
    <> word 4 (fromIntegral sectionOffset) <> word 4 0
    <> word 2 52 <> word 2 32 <> word 2 0 <> word 2 40 <> word 2 7 <> word 2 6
  section = B.concat . map (word 4)
  sections = B.replicate 40 0
    <> section [1,1,6,0x10000,52,128,0,0,4,0]
    <> section [7,1,2,0x10080,180,16,0,0,4,0]
    <> section [15,8,3,0x10100,0,1024,0,0,4,0]
    <> section [20,2,0,0,fromIntegral symbolOffset,fromIntegral (B.length symbols),5,1,4,16]
    <> section [28,3,0,0,fromIntegral namesOffset,fromIntegral (B.length names),0,0,1,0]
    <> section [36,3,0,0,fromIntegral sectionNamesOffset,fromIntegral (B.length sectionNames),0,0,1,0]
  word :: Int -> Word32 -> B.ByteString
  word bytes value = B.take bytes (wordBytes value)

runtimeManifestFixture :: B.ByteString -> Ram.RamPushManifest
runtimeManifestFixture runtime = Ram.RamPushManifest
  { Ram.manifestPath = "manifest.json", Ram.runtimePath = "runtime.bin"
  , Ram.manifestDigest = sha256Hex (sha256 "synthetic-runtime-manifest-v1")
  , Ram.sourceIdentity = [], Ram.allocationBase = Ram.Address 0x10000, Ram.allocationSize = B.length runtime
  , Ram.runtimeDigest = sha256Hex (sha256 runtime), Ram.runtimeBytes = runtime
  , Ram.manifestEntries = Ram.RamPushEntries (Ram.Address 0x10000) (Ram.Address 0x10010) (Ram.Address 0x10060)
  , Ram.manifestPublications =
      [ Ram.Publication index Ram.Setup (Ram.Address address) (Ram.WordValue 0x11111111) (Ram.WordValue 0x22222222) Ram.Both
      | (index,address) <- zip [222,221 .. 0] [0x20000,0x20004 .. 0x20378] ]
  , Ram.manifestBankVariant = Just Layout.standardBankVariant }

runtimeBindingTests :: Maybe Catalogue.OwnedUnionCatalogueInputs -> IO ()
runtimeBindingTests ownedInputs = do
  let text = runtimeTextFixture
      runtime = text <> B.pack [1 .. 16] <> B.replicate (0x1dc98 - 144) 0
      elf = runtimeElfFixture text runtimeSymbolsFixture
      manifest = runtimeManifestFixture runtime
      bind = bindModalRuntimeSource stockSettingsWriters
      symbolsWith name change = [if symbolName == name then change row else row | row@(symbolName,_,_,_,_) <- runtimeSymbolsFixture]
      shortWriter = runtimeElfFixture text (symbolsWith "store_new_words" (\(name,address,_,section,kind) -> (name,address,4,section,kind)))
      shortResident = runtimeElfFixture text (symbolsWith "rb_resident" (\(name,address,_,section,kind) -> (name,address,1020,section,kind)))
      falseWriter = runtimeElfFixture text (symbolsWith "store_new_words" (\(name,address,size,section,_) -> (name,address,size,section,0x11)))
      duplicateText = B.take 0x28 text <> wordBytes 0xe5813000 <> B.drop 0x2c text
      duplicateRuntime = duplicateText <> B.drop 128 runtime
      duplicateElf = runtimeElfFixture duplicateText runtimeSymbolsFixture
      shiftedEntry = manifest { Ram.manifestEntries = Ram.RamPushEntries (Ram.Address 0x10004) (Ram.Address 0x10010) (Ram.Address 0x10060) }
      mismatchedReadonly = B.take 128 runtime <> B.singleton 99 <> B.drop 129 runtime
      nonzeroResident = B.take 0x100 runtime <> B.singleton 1 <> B.drop 0x101 runtime
      malformed =
        [ ("partial writer symbol extent",manifest,shortWriter)
        , ("resident1020",manifest,shortResident)
        , ("writer is not function symbol",manifest,falseWriter)
        , ("duplicate source-bound STR",runtimeManifestFixture duplicateRuntime,duplicateElf)
        , ("manifest entry inside rather than at ELF function",shiftedEntry,elf)
        , ("stale runtime digest",manifest { Ram.runtimeDigest = replicate 64 '0' },elf)
        , ("malformed manifest digest",manifest { Ram.manifestDigest = "fixture" },elf)
        , ("allocation extent differs from bytes",manifest { Ram.allocationSize = 0x504 },elf)
        , ("readonly nontext bytes differ from runtime",runtimeManifestFixture mismatchedReadonly,elf)
        , ("resident initial bytes nonzero",runtimeManifestFixture nonzeroResident,elf)
        , ("missing writer symbol",manifest,runtimeElfFixture text (filter (\(name,_,_,_,_) -> name /= "store_new_words") runtimeSymbolsFixture))
        , ("duplicate writer symbol",manifest,runtimeElfFixture text (runtimeSymbolsFixture ++ [("store_new_words",0x10020,16,1,0x12)]))
        ]
  bound <- either (error . ("runtime source fixture: " ++)) pure (bind manifest elf)
  let evidence = modalRuntimeSourceJson bound
      lifetime = set "context_catalogue" (String "stock") (get "runtime_contract" evidence)
      rows = values (get "publications" lifetime)
      images = values (get "readonly" lifetime)
  check "runtime binding retains complete nontext readonly source" $
    length images == 2 && any (\entry -> get "start" entry == Number 0x10080
      && get "bytes" entry == array (map (Number . fromIntegral) ([1 .. 16] :: [Word32]))) images
  check "manifest physical publication vector order survives nonmonotone indices" $
    map (get "address") rows == map (Number . fromIntegral) ([0x20000,0x20004 .. 0x20378] :: [Word32])
  check "source binding retains runtime and complete ELF digests" $
    get "bound_elf_sha256" evidence == get "digest" (object ["digest" .= sha256Hex (sha256 elf)])
      && get "runtime_sha256" evidence == get "digest" (object ["digest" .= sha256Hex (sha256 runtime)])
      && get "manifest_sha256" evidence == String (T.pack (Ram.manifestDigest manifest))
  check "runtime-only source is not an installed lifetime request" $
    get "lifetime" evidence == Null && get "context_catalogue" (get "runtime_contract" evidence) == Null
  let renderRuntime = runtime <> B.replicate (0x3dd00 - B.length runtime) 0
      render = manifest
        { Ram.runtimeBytes = renderRuntime, Ram.allocationSize = B.length renderRuntime
        , Ram.runtimeDigest = sha256Hex (sha256 renderRuntime)
        , Ram.manifestBankVariant = Just Layout.modalRenderBankVariant
        , Ram.manifestPublications = Ram.manifestPublications manifest <>
          [Ram.Publication index Ram.Activation (Ram.Address address) (Ram.WordValue 0xe92d4ff0) (Ram.WordValue 0xea000000) Ram.Both
          | (index,address) <- zip [223 .. 227] [0x2037c,0x20380 .. 0x2038c]] }
  check "render variant binds its derived 228 publication vector" (not (isLeft (bind render elf)))
  check "modal lifecycle cannot claim the render lifetime vector"
    (isLeft (bind (render { Ram.manifestBankVariant = Just Layout.modalLifecycleBankVariant }) elf))
  check "render lifetime identity refuses an engine-sized vector"
    (isLeft (bind (render { Ram.manifestPublications = take 225 (Ram.manifestPublications render) }) elf))
  let hexAddress address = "0x" ++ replicate (8 - length digits) '0' ++ digits
        where digits = showHex (address :: Word32) ""
      legacyDocument = object
        [ "schema" .= (1 :: Int), "base" .= hexAddress 0x10000, "size" .= B.length renderRuntime
        , "runtime_sha256" .= sha256Hex (sha256 renderRuntime)
        , "source_identity" .= object ["fixture" .= replicate 64 '0']
        , "entry" .= object ["install" .= hexAddress 0x10000, "rollback" .= hexAddress 0x10010, "status" .= hexAddress 0x10060]
        , "publications" .=
          [ object
            [ "index" .= index, "address" .= hexAddress (0x50000 + 4 * fromIntegral index)
            , "old" .= ("0x11111111" :: String), "new" .= ("0x22222222" :: String)
            , "phase" .= (if index < 131 then "setup" else "activation" :: String), "core" .= ("both" :: String)
            ]
          | index <- [0 .. 224 :: Int]]
        ]
  legacy <- Ram.parseRamPushManifest "legacy-engine-manifest.json" (BL.toStrict (encode legacyDocument)) renderRuntime
  check "untagged legacy engine manifest retains its typed identity through runtime binding"
    (get "bank_variant" legacyDocument == Null && Ram.manifestBankVariant legacy == Just Layout.modalEngineBankVariant
      && not (isLeft (bind legacy elf)))
  mapM_ (\(label,description,source) -> check ("runtime source refuses " ++ label) (isLeft (bind description source))) malformed
  check "whole loader pins reject same-size changed source" $
    isLeft (bindModalLifetimeSource stockSettingsWriters manifest elf (B.replicate 0xdae0 0) (B.replicate 0xdaa0 0))
  stock <- either error pure (modalStock (B.replicate 252 0))
  base <- either error pure (modalRequest stock Nothing permitLimit)
  let contextRanges =
        [(0x40000,0x403a0),(0x403a4,0x403b0),(0x403b4,0x403c0),(0x403c4,0x403d0)
        ,(0x403d4,0x403e0),(0x403e4,0x403f0),(0x403f4,0x40400),(0x40404,0x4dae0)
        ,(0xd0000,0xd03a0),(0xd03a4,0xd03b0),(0xd03b4,0xd03c0),(0xd03c4,0xd03d0)
        ,(0xd03d4,0xd03e0),(0xd03e4,0xd03f0),(0xd03f4,0xd0400),(0xd0404,0xddaa0)] :: [(Word32,Word32)]
      context = [object ["start" .= low,"bytes" .= B.unpack (B.replicate (fromIntegral (high-low)) 0)] | (low,high) <- contextRanges]
      lifetimeLimit = Number (fromIntegral (modalLimitValue modalLifetimeObservationLimit))
      declaration = set "limit" lifetimeLimit (set "context_sources" (array context) (set "lifetime" lifetime (modalBeginRequestJson base)))
      changeLifetime key value = set "lifetime" (set key value lifetime) declaration
      malformedDeclarations =
        [ ("ordinary observation bound",set "limit" (Number 65536) declaration)
        , ("partial context",set "context_sources" (array (drop 1 context)) declaration)
        , ("extra context",set "context_sources" (array (context ++ take 1 context)) declaration)
        , ("reordered context",set "context_sources" (array (reverse context)) declaration)
        , ("mutable vector included",set "context_sources" (array (map (set "bytes" (array (replicate 0x3a4 (Number 0)))) (take 1 context) ++ drop 1 context)) declaration)
        , ("resident extent1020",changeLifetime "resident" (array [Number 0x10100,Number 0x104fc]))
        , ("resident outside runtime",changeLifetime "resident" (array [Number 0x30000,Number 0x30400]))
        , ("runtime alias",changeLifetime "runtime" (array [Number 0x40010000,Number 0x40010500]))
        , ("missing readonly source",changeLifetime "readonly" (array (drop 1 images)))
        , ("duplicate readonly source",changeLifetime "readonly" (array (images ++ take 1 images)))
        , ("wrong writer opcode",changeLifetime "install" (set "writer" (object ["pc" .= (0x10024 :: Word32),"word" .= (0 :: Int)]) (get "install" lifetime)))
        , ("entry source mismatch",changeLifetime "install" (set "entry" (object ["pc" .= (0x10000 :: Word32),"word" .= (1 :: Int)]) (get "install" lifetime)))
        , ("publication duplicate",changeLifetime "publications" (array (take 1 rows ++ take 1 rows ++ drop 2 rows)))
        , ("publication partial vector",changeLifetime "publications" (array (drop 1 rows)))
        , ("publication alias",changeLifetime "publications" (array (map (set "address" (Number 0x40020000)) (take 1 rows) ++ drop 1 rows)))
        , ("missing bank variant",set "lifetime" (case lifetime of Object fields -> Object (KM.delete "bank_variant" fields); other -> other) declaration)
        , ("unsupported bank variant",changeLifetime "bank_variant" (String "lifecycle,modal75"))
        , ("missing context catalogue",set "lifetime" (case lifetime of Object fields -> Object (KM.delete "context_catalogue" fields); other -> other) declaration)
        , ("unknown context catalogue",changeLifetime "context_catalogue" (String "unchecked"))
        , ("owned catalogue with other loader sources",changeLifetime "context_catalogue" (String "owned_union"))
        , ("missing settings reloads",set "lifetime" (case lifetime of Object fields -> Object (KM.delete "settings_reloads" fields); other -> other) declaration)
        , ("unaligned reload call",changeReload "call" (Number 0x006309ee))
        , ("reload return equal to its call",changeReload "return" (Number 0x006309ec))
        , ("unaligned copy store",changeStore "pc" (Number 0x00722136))
        , ("copy store of three bytes",changeStore "width" (Number 3))
        , ("repeated copy store",changeLifetime "settings_copy_stores" (array (replicate 2 stockStore)))
        , ("reload naming its own copy store beside the declared ones",changeReload "copy_store" (Number 0x00722134))
        , ("reload target before the settings block",changeReload "target" (array [Number 0x0096cc60, Number 0x0096cd8c]))
        , ("reload target past the settings block",changeReload "target" (array [Number 0x0096cc74, Number 0x0096ce28]))
        , ("empty reload target",changeReload "target" (array [Number 0x0096cc74, Number 0x0096cc74]))
        , ("copy store inside the setter",changeStore "pc" (Number 0x0062ff54))
        , ("reload call inside the runtime",changeReload "call" (Number 0x10000))
        , ("repeated reload sites",changeLifetime "settings_reloads" (array (replicate 2 stockReload)))
        , ("unknown reload key",changeLifetime "settings_reloads" (array [set "writer" (String "reload") stockReload]))
        , ("five reloads",changeLifetime "settings_reloads" (array [set "call" (Number (fromIntegral (0x00500000 + index * 8 :: Int))) stockReload | index <- [0 .. 4]]))
        ]
      stockReload = case get "settings_reloads" lifetime of Array entries | entry : _ <- foldr (:) [] entries -> entry; _ -> Null
      changeReload key value = changeLifetime "settings_reloads" (array [set key value stockReload])
      stockStore = object ["pc" .= (0x00722134 :: Word32), "width" .= (2 :: Int)]
      changeStore key value = changeLifetime "settings_copy_stores" (array [set key value stockStore])
  request <- either (error . ("lifetime declaration fixture: " ++)) pure (parseModalBeginRequest declaration)
  check "typed lifetime request preserves source images and physical vector order" (modalBeginRequestJson request == declaration)
  mapM_ (\(label,value) -> check ("lifetime request refuses " ++ label) (isLeft (parseModalBeginRequest value))) malformedDeclarations
  -- Synthetic loader spans contain only the sixteen stock context-store instructions.
  let fixtureStores =
        [(base_ + offset, opcode) | base_ <- [0x40000, 0xd0000]
          , (offset, opcode) <- [(0x240, 0xe5820000), (0x31c, 0xe5823000), (0x36b8, 0xe5821000)
            , (0x3690, 0xe5863000), (0x36f0, 0xe5863000), (0x3720, 0xe5863000)
            , (0x3848, 0xe5832000), (0x2440, 0xe5835000)]] :: [(Word32, Word32)]
      historicalContext stores =
        [object ["start" .= low, "bytes" .= B.unpack
          (foldr (\(pc, opcode) bytes -> let offset = fromIntegral (pc - low)
            in B.take offset bytes <> wordBytes opcode <> B.drop (offset + 4) bytes)
            (B.replicate (fromIntegral (high - low)) 0)
            [(pc, opcode) | (pc, opcode) <- stores, low <= pc, pc + 4 <= high])]
        | (low, high) <- contextRanges]
      untaggedLifetime = case lifetime of
        Object fields -> Object (KM.delete "context_catalogue" (KM.delete "property_delta_words" fields))
        other -> other
      recordedWith descriptor stores =
        let contexts = array (historicalContext stores)
            original = set "context_sources" contexts (set "lifetime" descriptor declaration)
            binding = object
              [ "loader_a_sha256" .= ("21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882" :: String)
              , "loader_b_sha256" .= ("8fb0c322a22443a3783cdab9071db17212a5629f6375646218ac1e043dc672ec" :: String)
              , "context_sources" .= contexts, "lifetime" .= descriptor ]
        in object ["schema" .= (2 :: Int), "request" .= original, "source" .= object ["lifetime" .= binding]]
      recorded = recordedWith untaggedLifetime
      historicalObservation = recorded fixtureStores
      incompatibleStores = [(pc, if pc == 0x436b8 then 0xe5001008 else opcode) | (pc, opcode) <- fixtureStores]
  historicalRequest <- either (error . ("historical stock fixture: " ++)) pure
    (parseRecordedModalBeginRequest historicalObservation)
  check "current requests refuse an absent catalogue tag"
    (isLeft (parseModalBeginRequest (get "request" historicalObservation)))
  check "current requests refuse an unknown catalogue tag"
    (isLeft (parseModalBeginRequest (changeLifetime "context_catalogue" (String "unknown"))))
  check "recorded stock requests refuse owned-context instructions"
    (isLeft (parseRecordedModalBeginRequest (recorded incompatibleStores)))
  check "recorded stock requests require their original observation schema"
    (isLeft (parseRecordedModalBeginRequest (set "schema" (Number 3) historicalObservation)))
  check "recorded stock requests require their pinned loader binding"
    (isLeft (parseRecordedModalBeginRequest
      (set "source" (object ["lifetime" .= set "loader_a_sha256" (String (T.replicate 64 "0"))
        (get "lifetime" (get "source" historicalObservation))]) historicalObservation)))
  check "recorded stock requests refuse context bytes differing from their source binding"
    (isLeft (parseRecordedModalBeginRequest
      (set "request" (set "context_sources" (array context) (get "request" historicalObservation)) historicalObservation)))
  check "recorded stock requests refuse property publication extensions"
    (isLeft (parseRecordedModalBeginRequest (recordedWith (set "property_delta_words" (Number 1) untaggedLifetime) fixtureStores)))
  expectedWrites <- either error pure (modalLifetimeWatchRanges request)
  -- Task 33's stack where the composed image's task records put it.
  let stackGuard = object
        [ "node" .= (0x4006060c :: Word32), "creation" .= (0x4005c3ac :: Word32)
        , "entry" .= (0x01109130 :: Word32), "base" .= (0x00a4be00 :: Word32)
        , "size" .= (4096 :: Word32), "guard_bytes" .= (64 :: Word32)
        , "baseline" .= ([0 .. 63] :: [Word32]) ]
      guardedDeclaration value = changeLifetime "task33_stack_guard" value
  guardedRequest <- either error pure (parseModalBeginRequest (guardedDeclaration stackGuard))
  check "task33 guard request preserves its pinned identity and baseline"
    (modalBeginRequestJson guardedRequest == guardedDeclaration stackGuard)
  guardedWrites <- either error pure (modalLifetimeWatchRanges guardedRequest)
  check "task33 guard adds exactly its bottom 64 bytes to continuous write coverage"
    (guardedWrites == unionWatchRanges (range 0x00a4be00 0x00a4be40 : expectedWrites))
  forM_ ["node", "creation", "entry", "size", "guard_bytes"] $ \key ->
    check ("task33 guard refuses a different " ++ show key)
      (isLeft (parseModalBeginRequest (guardedDeclaration (set key (Number 0) stackGuard))))
  forM_ [Null, array [], array (replicate 63 (Number 0)), array (replicate 65 (Number 0))
        , array (Number 256 : replicate 63 (Number 0))] $ \baseline ->
    check "task33 guard refuses a malformed baseline"
      (isLeft (parseModalBeginRequest (guardedDeclaration (set "baseline" baseline stackGuard))))
  check "task33 guard refuses an unknown field"
    (isLeft (parseModalBeginRequest (guardedDeclaration (set "extra" Null stackGuard))))
  check "task33 guard refuses null"
    (isLeft (parseModalBeginRequest (guardedDeclaration Null)))
  let fetches = unionWatchRanges (range 0x00bfb028 0x00bfb124 :
        [range pc (pc+4) | pc <- [0x10000,0x10010,0x10024,0x10044,0x40240,0x4031c,0x436b8,0x43690,0x436f0
          ,0x43720,0x43848,0x42440,0xd0240,0xd031c,0xd36b8,0xd3690,0xd36f0,0xd3720,0xd3848,0xd2440]])
      fetchJson spans = object ["sources" .= ([] :: [Value]), "ranges" .= map pair spans]
      reloadSpans = [range 0x006309ec 0x006309f0, range 0x006309f0 0x006309f4, range 0x00637ee4 0x00637ee8, range 0x00637ee8 0x00637eec, range 0x0062fef0 0x0062fef4, range 0x0062fef4 0x0062fef8]
      watch spans records = digested (object
        [ "enabled" .= True, "views" .= ("fixed" :: String), "ranges" .= map pair (unionWatchRanges (spans ++ reloadSpans)), "records" .= records, "violation" .= Null
        , "classes" .= ([object ["range" .= pair span_, "kinds" .= (["cpu-write","host-write","model-bus-write"] :: [String])] | span_ <- spans]
            ++ [object ["range" .= pair span_, "kinds" .= (["cpu-fetch"] :: [String])] | span_ <- reloadSpans])
        , "fetch_attribution" .= fetchJson fetches ])
      addresses = [0x20000,0x20004 .. 0x20378] :: [Word32]
      writes =
        [set "pc" (Number 0x10024) (set "value" (Number 0x22222222) (set "before" (array (replicate 4 (Number 0x11)))
          (cpu 0 address address 4 clock))) | (address,clock) <- zip addresses [1 ..]]
        ++ [set "pc" (Number 0x10044) (set "value" (Number 0x11111111) (set "before" (array (replicate 4 (Number 0x22)))
          (cpu 1 address address 4 clock))) | (address,clock) <- zip (reverse addresses) [224 ..]]
      fullWatch = watch expectedWrites writes
      exactReceipt = foldr (\key value -> set key (Number 0) value) (completedReceipt 223)
        ["checked_resource_writes","checked_identity_writes","checked_scheduler_writes","checked_context_writes","checked_vfp_owner_writes","audited_writes","admitted_settings_writes","admitted_reload_writes"]
      clean = set "watch" (withoutRecords fullWatch) (set "lifetime" exactReceipt (set "task_identity_verified" (Bool False)
        (set "task_entries" (array []) (completedEnvelope 223))))
  let watchedCount = length (unionWatchRanges (expectedWrites ++ reloadSpans))
  rangeBound <- either error pure (watchRangeLimit watchedCount)
  shortRangeBound <- either error pure (watchRangeLimit (watchedCount - 1))
  fullAcknowledgement <- either error pure (lifetimeWatchAcknowledgement fullWatch >>= parseModalLifetimeWatchAck)
  fullObservation <- either error pure (parseModalLifetimeWatch modalLifetimeWriterLimit fullWatch)
  check "continuous source watch exceeds only the unchanged UI range cap" $
    length expectedWrites > 8 && isLeft (checkExecutionWrites ForbidProtectedWrites modalLifetimeWriterLimit expectedWrites reloadSpans fullAcknowledgement fullObservation)
  check "source-bound checker refuses more ranges than its explicit bound" $
    isLeft (checkExecutionWritesWithRangeLimit shortRangeBound ForbidProtectedWrites modalLifetimeWriterLimit expectedWrites reloadSpans fullAcknowledgement fullObservation)
  check "source-bound checker accepts its complete finite range bound" $
    not (isLeft (checkExecutionWritesWithRangeLimit rangeBound ForbidProtectedWrites modalLifetimeWriterLimit expectedWrites reloadSpans fullAcknowledgement fullObservation))
  check "array audit refuses a watch without the reload fetch classes" $
    isLeft (checkLifetimeArrayAudit request (Right (set "classes" (array (take (length expectedWrites) (values (get "classes" fullWatch)))) fullWatch))
      (parseFinalModalWatch fullWatch))
  audit <- either error pure (checkLifetimeArrayAudit request (Right fullWatch) (parseFinalModalWatch fullWatch))
  report <- either error pure (parseModalReport permitLimit clean)
  finalFull <- either error pure (parseFinalModalWatch fullWatch)
  check "stock223 full lifetime binds to its request and every raw write" (checkCompletedModalLifetime request audit finalFull report == Right ())
  let guardReceipt = foldr (uncurry set) stackGuard
        [ ("scope", String "diagnostic_only_bottom_guard_write_attempts")
        , ("priority", Number 8), ("task_id", Number 33), ("created", Number 1) ]
      guardedWatch = watch guardedWrites writes
      guardedClean = set "watch" (withoutRecords guardedWatch)
        (set "lifetime" (set "task33_stack_guard" guardReceipt exactReceipt) clean)
  guardedReport <- either error pure (parseModalReport permitLimit guardedClean)
  check "typed lifetime report preserves the complete optional guard receipt"
    (modalReportJson guardedReport == guardedClean)
  guardedBegin <- either error pure (parseModalReport permitLimit (set "enabled" (Bool True) guardedClean))
  check "guarded begin binds its receipt baseline and descriptor to the request"
    (checkModalBegin guardedRequest guardedBegin == Right ())
  check "unrequested guard receipt refuses"
    (isLeft (checkModalBegin request guardedBegin))
  unguardedBegin <- either error pure (parseModalReport permitLimit (set "enabled" (Bool True) clean))
  check "requested guard receipt may not disappear"
    (isLeft (checkModalBegin guardedRequest unguardedBegin))
  forM_ [ set "scope" (String "whole-task-safe") guardReceipt, set "priority" (Number 9) guardReceipt
        , set "task_id" (Number 34) guardReceipt, set "created" (Number 0) guardReceipt
        , set "baseline" (array []) guardReceipt, Null ] $ \invalid ->
    check "malformed guard receipt refuses"
      (isLeft (parseModalReport permitLimit (set "lifetime" (set "task33_stack_guard" invalid exactReceipt) clean)))
  changedGuardBegin <- either error pure (parseModalReport permitLimit
    (set "enabled" (Bool True) (set "lifetime"
      (set "task33_stack_guard" (set "baseline" (array (replicate 64 (Number 0))) guardReceipt) exactReceipt) clean)))
  check "different guard baseline refuses before installation"
    (isLeft (checkModalBegin guardedRequest changedGuardBegin))
  guardedFinal <- either error pure (parseFinalModalWatch guardedWatch)
  guardedAudit <- either error pure (checkLifetimeArrayAudit guardedRequest (Right guardedWatch) (Right guardedFinal))
  check "completed guarded lifetime keeps the exact source and raw write coverage"
    (checkCompletedModalLifetime guardedRequest guardedAudit guardedFinal guardedReport == Right ())
  let guardWrite = set "before" (array (map Number [0,1,2,3])) (set "value" (Number 0x03020100)
        (cpu 0 0x00a4be00 0x00a4be00 4 550))
      attemptedGuardWatch = watch guardedWrites (writes ++ [guardWrite])
      balancedGuardReceipt = set "checked_context_writes"
        (case get "checked_context_writes" exactReceipt of Number count -> Number (count + 1); _ -> error "context counter fixture")
        (set "task33_stack_guard" guardReceipt exactReceipt)
      attemptedGuardClean = set "watch" (withoutRecords attemptedGuardWatch) (set "lifetime" balancedGuardReceipt clean)
  attemptedGuardReport <- either error pure (parseModalReport permitLimit attemptedGuardClean)
  attemptedGuardFinal <- either error pure (parseFinalModalWatch attemptedGuardWatch)
  attemptedGuardAudit <- either error pure (checkLifetimeArrayAudit guardedRequest (Right attemptedGuardWatch) (Right attemptedGuardFinal))
  check "same-value guard write refuses independently of claimed healthy native counters"
    (isLeft (checkCompletedModalLifetime guardedRequest attemptedGuardAudit attemptedGuardFinal attemptedGuardReport))
  otherDigest <- either error pure (parseFinalModalWatch (set "records_sha256" (String (T.replicate 64 "0")) fullWatch))
  check "an equal row count with another row digest refuses" (isLeft (checkCompletedModalLifetime request audit otherDigest report))
  check "source-bound cache-only attribution binds every protected point" (checkModalLifetimeWatchSources request fullWatch == Right ())
  check "missing protected instruction fetch refuses" (isLeft (checkModalLifetimeWatchSources request
    (set "fetch_attribution" (fetchJson (drop 1 fetches)) fullWatch)))
  forM_ ownedInputs $ \inputs -> do
    _ <- either error pure (Catalogue.bindOwnedUnionContextCatalogue inputs)
    let encodeContext domainBase loader =
          [object ["start" .= low, "bytes" .= B.unpack (B.take (fromIntegral (high-low))
            (B.drop (fromIntegral (low-domainBase)) loader))]
          | (low, high) <- contextRanges, low >= domainBase
          , high <= domainBase + fromIntegral (B.length loader)]
        ownedContext = encodeContext 0x40000 (Catalogue.catalogueLoaderA inputs)
          ++ encodeContext 0xd0000 (Catalogue.catalogueLoaderB inputs)
        ownedDeclaration = set "context_sources" (array ownedContext)
          (changeLifetime "context_catalogue" (String "owned_union"))
        ownedFetches = unionWatchRanges (range 0x00bfb028 0x00bfb124 :
          [range pc (pc+4) | pc <- [0x10000,0x10010,0x10024,0x10044
            ,0x40240,0x4031c,0x43d48,0x43d2c,0x43d84,0x43db8,0x43848,0x42440
            ,0xd0240,0xd031c,0xd3d04,0xd3ce8,0xd3d40,0xd3d74,0xd3848,0xd2440]])
        ownedWatch = set "fetch_attribution" (fetchJson ownedFetches) fullWatch
    ownedRequest <- either error pure (parseModalBeginRequest ownedDeclaration)
    check "source-qualified owned catalogue consumes the SDK's actual owned fetch ranges"
      (checkModalLifetimeWatchSources ownedRequest ownedWatch == Right ())
    check "owned fetch validation retains the separate stock catalogue"
      (isLeft (checkModalLifetimeWatchSources ownedRequest fullWatch)
        && isLeft (checkModalLifetimeWatchSources request ownedWatch))
    ownedAudit <- either error pure (checkLifetimeArrayAudit ownedRequest (Right ownedWatch) (parseFinalModalWatch ownedWatch))
    ownedFinal <- either error pure (parseFinalModalWatch ownedWatch)
    ownedReport <- either error pure (parseModalReport permitLimit (set "watch" (withoutRecords ownedWatch) clean))
    check "completed owned-catalogue audit consumes its bound instruction profile"
      (checkCompletedModalLifetime ownedRequest ownedAudit ownedFinal ownedReport == Right ())
  linked <- either error pure (modalLinked (watchAddress 0x10000) text)
  scope <- either error pure (modalScope linked (range 0x10000 0x10038) (range 0x10038 0x10060)
    (ModalHelpers (range 0x10060 0x10070) (range 0x10070 0x10080)) (Just (watchAddress 0x10060)))
  scopedBase <- either error pure (modalRequest stock (Just (linked, scope)) permitLimit)
  let installedBranch = 0xea000abc :: Word32
      scopedPublications = rows ++ [object ["address" .= (0x00bfb028 :: Word32), "old" .= (0 :: Word32), "new" .= installedBranch]]
      scopedLifetime = set "bank_variant" (String "modal75") (set "publications" (array scopedPublications) (set "readonly" (array (drop 1 images)) lifetime))
      scopedDeclaration = set "limit" lifetimeLimit (set "context_sources" (array context) (set "lifetime" scopedLifetime (modalBeginRequestJson scopedBase)))
      helperFetches = unionWatchRanges (range 0x10000 0x10080 : fetches)
      truncatedHelperFetches = unionWatchRanges (range 0x10000 0x1007c : fetches)
  scopedRequest <- either error pure (parseModalBeginRequest scopedDeclaration)
  let ownedOriginalLifetime = case scopedLifetime of
        Object fields -> Object (KM.delete "context_catalogue" (KM.delete "property_delta_words" fields))
        other -> other
      ownedOriginalRequest = set "context_sources" (get "context_sources" (get "request" historicalObservation))
        (set "lifetime" ownedOriginalLifetime scopedDeclaration)
      ownedOriginalBinding = set "lifetime" (set "readonly" (array images) ownedOriginalLifetime)
        (get "lifetime" (get "source" historicalObservation))
      ownedHistoricalObservation = object
        ["schema" .= (2 :: Int), "request" .= ownedOriginalRequest, "source" .= object ["lifetime" .= ownedOriginalBinding]]
  ownedHistoricalRequest <- either (error . ("historical owned fixture: " ++)) pure
    (parseRecordedModalBeginRequest ownedHistoricalObservation)
  check "recorded owned requests require the separately declared linked source"
    (isLeft (parseRecordedModalBeginRequest
      (set "source" (object ["lifetime" .= set "lifetime" ownedOriginalLifetime ownedOriginalBinding])
        ownedHistoricalObservation)))
  let renderHooks = [0x01164e1c,0x01163f2c,0x011662a0] :: [Word32]
      renderRows = rows ++
        [object ["address" .= address,"old" .= (0xe92d4ff0 :: Word32),"new" .= (0xea000000 :: Word32)]
        | address <- [0x00bfb028,0x00bf95c8] ++ renderHooks]
      renderDeclaration publications_ = set "lifetime"
        (set "bank_variant" (String "modal75,menu-engine,render") (set "publications" (array publications_) scopedLifetime)) scopedDeclaration
  renderRequest <- either (error . ("render lifetime declaration: " ++)) pure (parseModalBeginRequest (renderDeclaration renderRows))
  renderRanges <- either error pure (modalLifetimeWatchRanges renderRequest)
  check "all three render hooks enter the Haskell lifetime write watches"
    (all (\address -> any (\span_ -> let (low,high) = watchRangeBounds span_ in low <= fromIntegral address && fromIntegral address + 4 <= high) renderRanges) renderHooks)
  let propertyTemplate = renderDeclaration renderRows
      propertyRows :: Word32 -> [Value]
      propertyRows delta = take 205 rows ++ drop 223 renderRows ++
        [object ["address" .= (0x62c120 + 4 * index :: Word32), "old" .= (0 :: Word32), "new" .= (1 :: Word32)]
        | index <- [0 .. delta - 1]]
      propertyDeclaration :: Word32 -> Value
      propertyDeclaration delta = set "lifetime"
        (set "property_delta_words" (Number (fromIntegral delta))
        (set "runtime" (array [Number 0x10000, Number 0x4dc80])
        (set "publications" (array (propertyRows delta)) (get "lifetime" propertyTemplate)))) propertyTemplate
      preparedReceipt :: Word32 -> Value
      preparedReceipt delta = foldr (\key -> set key Null)
        (set "phase" (String "prepared") (set "forward_writes" (Number 0) (set "reverse_writes" (Number 0)
        (set "publication_count" (Number (fromIntegral (210 + delta)))
        (set "property_delta_words" (Number (fromIntegral delta)) exactReceipt)))))
        ["install_core", "rollback_core"]
      beginValue receipt = set "enabled" (Bool True)
        (set "policy" (String "scoped-owned75") (set "lifetime" receipt clean))
  forM_ [1, 18, 3767] $ \delta -> do
    let value = propertyDeclaration delta
    propertyRequest <- either error pure (parseModalBeginRequest value)
    check "bounded property plan survives its public wire round trip"
      (modalBeginRequestJson propertyRequest == value)
    propertyBegin <- either error pure (parseModalReport permitLimit (beginValue (preparedReceipt delta)))
    check "initial receipt binds the exact typed property plan"
      (checkModalBegin propertyRequest propertyBegin == Right ())
  propertyRequest <- either error pure (parseModalBeginRequest (propertyDeclaration 18))
  let eighteen = propertyDeclaration 18
      changeProperty key value = set "lifetime" (set key value (get "lifetime" eighteen)) eighteen
      changedFirstCarrier change = changeProperty "publications"
        (array (take 210 (propertyRows 18) ++ [change (propertyRows 18 !! 210)] ++ drop 211 (propertyRows 18)))
      ordinaryReceipt = case preparedReceipt 18 of
        Object fields -> Object (KM.delete "property_delta_words" fields)
        value -> value
  ordinaryBegin <- either error pure (parseModalReport permitLimit (beginValue ordinaryReceipt))
  check "ordinary render and property plans cannot be inferred from their equal228 publication counts"
    (checkModalBegin renderRequest ordinaryBegin == Right ()
      && isLeft (checkModalBegin propertyRequest ordinaryBegin))
  forM_ [ ordinaryReceipt, set "property_delta_words" (Number 17) (preparedReceipt 18)
        , set "publication_count" (Number 227) (preparedReceipt 18), Null ] $ \receipt -> do
    wrongBegin <- either error pure (parseModalReport permitLimit (beginValue receipt))
    check "initial property receipt rejects absent or mismatched source plans"
      (isLeft (checkModalBegin propertyRequest wrongBegin))
  forM_ [ changeProperty "property_delta_words" (Number 0)
        , changeProperty "property_delta_words" (Number 3768)
        , changeProperty "property_delta_words" (Number 17)
        , changeProperty "bank_variant" (String "modal75,menu-engine")
        , changeProperty "runtime" (array [Number 0x10000, Number 0x2dc98])
        , changedFirstCarrier (set "address" (Number 0x62fbfc))
        , changedFirstCarrier (set "new" (Number 0))
        , changedFirstCarrier (set "address" (Number 0x61eac4))
        , changedFirstCarrier (set "address" (Number 0x625064)) ] $ \invalid ->
    check "property source refuses wrong counts, runtime, carrier and legacy table publications"
      (isLeft (parseModalBeginRequest invalid))
  forM_ [225,226,227] $ \index -> do
    let change row = take index renderRows ++ [row] ++ drop (index+1) renderRows
    check "missing render hook refuses in Haskell"
      (isLeft (parseModalBeginRequest (renderDeclaration (change (set "address" (Number 0x1201000) (renderRows !! index))))))
    check "wrong render hook stock word refuses in Haskell"
      (isLeft (parseModalBeginRequest (renderDeclaration (change (set "old" (Number 0xe1a00000) (renderRows !! index))))))
  check "continuous static fetch coverage includes every helper instruction" $
    checkModalLifetimeWatchSources scopedRequest (set "fetch_attribution" (fetchJson helperFetches) fullWatch) == Right ()
  check "missing final call-helper instruction refuses source coverage" $
    isLeft (checkModalLifetimeWatchSources scopedRequest (set "fetch_attribution" (fetchJson truncatedHelperFetches) fullWatch))
  scopedWrites <- either error pure (modalLifetimeWatchRanges scopedRequest)
  let forwardEntry = set "pc" (Number 0x10024) (set "value" (Number (fromIntegral installedBranch))
        (cpu 0 0x00bfb028 0x00bfb028 4 224))
      reverseEntry = set "pc" (Number 0x10044) (set "before" (array (map (Number . fromIntegral) (B.unpack (wordBytes installedBranch))))
        (cpu 1 0x00bfb028 0x00bfb028 4 225))
      reverseRows = zipWith (\clock row -> set "tick" (Number (fromIntegral clock)) (set "instructions" (Number (fromIntegral clock)) row))
        [226 :: Integer ..] (drop 223 writes)
      scopedWatch = set "fetch_attribution" (fetchJson helperFetches)
        (watch scopedWrites (take 223 writes ++ [forwardEntry,reverseEntry] ++ reverseRows))
      scopedSummary = withoutRecords scopedWatch
      scopedCounts = object ["observations" .= (4 :: Int), "entries" .= (2 :: Int), "owned_handoffs" .= (1 :: Int)
        , "fallback_handoffs" .= (1 :: Int), "returns" .= (2 :: Int), "active_frames" .= (0 :: Int), "peak_core_depth" .= (1 :: Int)]
      scopedReceipt = set "publication_count" (Number 224) (set "forward_writes" (Number 224) (set "reverse_writes" (Number 224) exactReceipt))
      installedTask = set "fetch" (set "bytes" (array (map (Number . fromIntegral) (B.unpack (wordBytes installedBranch))))
        (get "fetch" taskEntry)) taskEntry
      completedScoped = set "policy" (String "scoped-owned75") (set "counts" scopedCounts
        (set "captured_domains" (array [set "controller" (Number 75) domain])
        (set "task_entries" (array [installedTask]) (set "watch" scopedSummary (set "lifetime" scopedReceipt (completedEnvelope 224))))))
  scopedAudit <- either error pure (checkLifetimeArrayAudit scopedRequest (Right scopedWatch) (parseFinalModalWatch scopedWatch))
  installedReport <- either error pure (parseModalReport permitLimit completedScoped)
  finalScoped <- either error pure (parseFinalModalWatch scopedWatch)
  check "owned fetch binds the installed branch publication" (checkCompletedModalLifetime scopedRequest scopedAudit finalScoped installedReport == Right ())
  let stockTask = set "fetch" (set "bytes" (array (replicate 4 (Number 0))) (get "fetch" taskEntry)) taskEntry
  stockReport <- either error pure (parseModalReport permitLimit (set "task_entries" (array [stockTask]) completedScoped))
  check "owned fetch rejects the pre-install stock word" (isLeft (checkCompletedModalLifetime scopedRequest scopedAudit finalScoped stockReport))
  let retiredPairs = [[0x00c7aef4, 0x00c7af6c], [0x00c7af6c, 0x00c7afc8]] :: [[Word32]]
      retiredSpans = [range 0x00c7aef4 0x00c7af6c, range 0x00c7af6c 0x00c7afc8]
      retiredDeclarationWith pairs = set "limit" lifetimeLimit (set "context_sources" (array context)
        (set "lifetime" (set "retired" (get "r" (object ["r" .= (pairs :: [[Word32]])])) scopedLifetime) (modalBeginRequestJson scopedBase)))
  retiredRequest <- either (error . ("retired declaration fixture: " ++)) pure (parseModalBeginRequest (retiredDeclarationWith retiredPairs))
  check "typed lifetime request preserves adjacent retired extents" (modalBeginRequestJson retiredRequest == retiredDeclarationWith retiredPairs)
  retiredSource <- maybe (error "retired declaration fixture lacks its lifetime") pure (modalRequestLifetime retiredRequest)
  let retiredOf = get "retired" . get "lifetime" . modalLifetimeSourceJson
      pairsValue pairs = get "r" (object ["r" .= (pairs :: [[Word32]])])
  check "added retired extents join the source's own"
    (fmap retiredOf (withRetiredExecution [range 0x00c7b000 0x00c7b010] retiredSource)
      == Right (pairsValue (retiredPairs ++ [[0x00c7b000, 0x00c7b010]])))
  check "an added retired extent overlapping the source's own refuses"
    (isLeft (withRetiredExecution [range 0x00c7af00 0x00c7af10] retiredSource))
  mapM_ (\(label, pairs) -> check ("lifetime request refuses retired " ++ label) (isLeft (parseModalBeginRequest (retiredDeclarationWith pairs))))
    [ ("overlap", [[0x00c7aef4, 0x00c7af70], [0x00c7af6c, 0x00c7afc8]])
    , ("unaligned", [[0x00c7aef6, 0x00c7af6c]])
    , ("empty extent", [[0x00c7aef4, 0x00c7aef4]])
    , ("inside runtime", [[0x10000, 0x10010]])
    , ("65 extents", [[0x00c00000 + index * 8, 0x00c00004 + index * 8] | index <- [0 .. 64]]) ]
  check "retired extent over the watched action table refuses its watch ranges"
    (isLeft (parseModalBeginRequest (retiredDeclarationWith [[0x00d04080, 0x00d04090]]) >>= modalLifetimeWatchRanges))
  check "adjacent retired extents merge in the watched union" (unionWatchRanges retiredSpans == [range 0x00c7aef4 0x00c7afc8])
  let fetchRow physical clock = set "source" (String "cpu-fetch") (set "value" Null (set "before" Null
        (set "pc" (Number (fromIntegral physical)) (cpu 0 physical physical 4 clock))))
      retiredWatch records = set "fetch_attribution" (fetchJson helperFetches) (digested (object
        [ "enabled" .= True, "views" .= ("fixed" :: String), "ranges" .= map pair (unionWatchRanges (scopedWrites ++ retiredSpans ++ reloadSpans))
        , "records" .= records, "violation" .= Null
        , "classes" .= ([object ["range" .= pair span_, "kinds" .= (["cpu-write","host-write","model-bus-write"] :: [String])] | span_ <- scopedWrites]
            ++ [object ["range" .= pair span_, "kinds" .= (["cpu-fetch"] :: [String])] | span_ <- retiredSpans ++ reloadSpans])
        , "fetch_attribution" .= fetchJson fetches ]))
      published = take 223 writes ++ [forwardEntry, reverseEntry] ++ reverseRows
      completes request_ rowsWatch = either (const False) (const True) $ do
        audit_ <- checkLifetimeArrayAudit request_ (Right rowsWatch) (parseFinalModalWatch rowsWatch)
        final_ <- parseFinalModalWatch rowsWatch
        report_ <- parseModalReport permitLimit (set "watch" (withoutRecords rowsWatch) completedScoped)
        checkCompletedModalLifetime request_ audit_ final_ report_
  check "completed lifetime accepts the retired watch without fetch rows" (completes retiredRequest (retiredWatch published))
  check "completed lifetime accepts a retired fetch before the first forward write"
    (completes retiredRequest (retiredWatch (fetchRow 0x00c7af6c 0 : published)))
  check "completed lifetime accepts a retired fetch after the last reverse write"
    (completes retiredRequest (retiredWatch (published ++ [fetchRow 0x00c7aef4 9000])))
  check "completed lifetime refuses a retired fetch between publication writes"
    (not (completes retiredRequest (retiredWatch (take 10 published ++ [fetchRow 0x00c7af6c 10] ++ drop 10 published))))
  check "completed lifetime refuses a fetch outside every retired extent"
    (not (completes retiredRequest (retiredWatch (published ++ [fetchRow 0x00c7afc8 9000]))))
  check "a request without retired extents refuses a retired-extent fetch row"
    (not (completes scopedRequest (set "classes" (get "classes" scopedWatch) (set "ranges" (get "ranges" scopedWatch)
      (retiredWatch (published ++ [fetchRow 0x00c7aef4 9000]))))))
  let settingsRow pc = set "pc" (Number pc) (set "value" (Number 0x21) (set "before" (array [Number 0x20]) (cpu 0 0x0096ccca 0x0096ccca 1 100)))
      settingsWatch pc = set "fetch_attribution" (fetchJson helperFetches) (watch scopedWrites (take 100 published ++ [settingsRow pc] ++ drop 100 published))
      settingsCompletesWith resource setter reload rowsWatch = either (const False) (const True) $ do
        audit_ <- checkLifetimeArrayAudit scopedRequest (Right rowsWatch) (parseFinalModalWatch rowsWatch)
        final_ <- parseFinalModalWatch rowsWatch
        report_ <- parseModalReport permitLimit (set "watch" (withoutRecords rowsWatch) (set "lifetime"
          (set "admitted_reload_writes" (Number reload) (set "admitted_settings_writes" (Number setter)
            (set "checked_resource_writes" (Number resource) scopedReceipt))) completedScoped))
        checkCompletedModalLifetime scopedRequest audit_ final_ report_
      settingsCompletes admitted = settingsCompletesWith 1 admitted 0
  check "a counted settings change from the stock property setter completes" (settingsCompletes 1 (settingsWatch 0x0062ff54))
  check "an uncounted settings change from the stock property setter refuses" (not (settingsCompletes 0 (settingsWatch 0x0062ff54)))
  check "a settings change from outside every settings writer refuses" (not (settingsCompletes 1 (settingsWatch 0x0072212c)))
  check "the completed settings writes name the setter row"
    (fmap (map (get "pc") . values . get "writes" . settingsWritesJson)
      (parseFinalModalWatch (settingsWatch 0x0062ff54) >>= completedSettingsWrites scopedRequest) == Right [Number 0x0062ff54])
  check "historical stock evidence derives the original setter effect"
    (fmap (map (\write -> (get "writer" write, get "pc" write, get "value" write)) . values . get "writes" . settingsWritesJson)
      (parseFinalModalWatch (settingsWatch 0x0062ff54) >>= completedSettingsWrites historicalRequest)
      == Right [(String "setter", Number 0x0062ff54, Number 0x21)])
  check "historical scoped evidence derives the original setter effect"
    (fmap (map (\write -> (get "writer" write, get "pc" write, get "value" write)) . values . get "writes" . settingsWritesJson)
      (parseFinalModalWatch (settingsWatch 0x0062ff54) >>= completedSettingsWrites ownedHistoricalRequest)
      == Right [(String "setter", Number 0x0062ff54, Number 0x21)])
  let fetchOn core physical = set "core" (toJSON (core :: Int)) (fetchRow physical 100)
      reloadStore core address = set "pc" (Number 0x00722134) (set "value" (Number 0xa9c9) (set "before" (array [Number 0x20, Number 0x20])
        (cpu core address address 2 100)))
      reloadWatch reloadRows = set "fetch_attribution" (fetchJson helperFetches) (watch scopedWrites (take 100 published ++ reloadRows ++ drop 100 published))
      bracketed = [fetchOn 0 0x006309ec, reloadStore 0 0x0096cc74, fetchOn 0 0x006309f0]
      setterThenReload = [settingsRow 0x0062ff54] ++ bracketed
  check "a counted reload copy store inside its call bracket completes" (settingsCompletesWith 1 0 1 (reloadWatch bracketed))
  check "an uncounted reload copy store refuses" (not (settingsCompletesWith 1 0 0 (reloadWatch bracketed)))
  check "a reload copy store counted as a setter write refuses" (not (settingsCompletesWith 1 1 0 (reloadWatch bracketed)))
  check "setter and reload stores complete with both counters" (settingsCompletesWith 2 1 1 (reloadWatch setterThenReload))
  check "the completed settings writes order setter and reload rows with their writer kinds"
    (fmap (map (\write -> (get "writer" write, get "pc" write)) . values . get "writes" . settingsWritesJson)
      (parseFinalModalWatch (reloadWatch setterThenReload) >>= completedSettingsWrites scopedRequest)
      == Right [(String "setter", Number 0x0062ff54), (String "reload", Number 0x00722134)])
  pieces <- newIORef (BL.toChunks (encode (reloadWatch setterThenReload)))
  streamedSettings <- readFinalModalWatchFrom (atomicModifyIORef' pieces $ \remaining -> case remaining of
    [] -> ([], B.empty)
    part : rest -> (rest, part))
  check "streamed raw watch preserves ordered setter and reload consumer effects"
    (fmap (map (\write -> (get "writer" write, get "pc" write)) . values . get "writes" . settingsWritesJson)
      (streamedSettings >>= completedSettingsWrites scopedRequest)
      == Right [(String "setter", Number 0x0062ff54), (String "reload", Number 0x00722134)])
  mapM_ (\(label, rows_) -> check ("a reload copy store refuses " ++ label) (not (settingsCompletesWith 1 0 1 (reloadWatch rows_))))
    [ ("without its call fetch", [reloadStore 0 0x0096ccd2, fetchOn 0 0x006309f0])
    , ("after its return fetch", [fetchOn 0 0x006309ec, fetchOn 0 0x006309f0, reloadStore 0 0x0096cc74])
    , ("after a return fetch alone", [fetchOn 0 0x006309f0, reloadStore 0 0x0096cc74])
    , ("on the other core", [fetchOn 1 0x006309ec, reloadStore 0 0x0096cc74, fetchOn 1 0x006309f0])
    , ("from another PC", [fetchOn 0 0x006309ec, set "pc" (Number 0x00722138) (reloadStore 0 0x0096cc74), fetchOn 0 0x006309f0])
    , ("outside its target", [fetchOn 0 0x006309ec, reloadStore 0 0x0096cc70, fetchOn 0 0x006309f0]) ]
  let identityStore core address = set "value" (Number 0x2020) (reloadStore core address)
      wordStore = set "pc" (Number 0x00722134) (set "value" (Number 0x20202020) (set "before" (array (replicate 4 (Number 0x20)))
        (cpu 0 0x0096cc74 0x0096cc74 4 100)))
  check "an unchanged copy store advances the cursor to the next admitted halfword"
    (settingsCompletesWith 2 0 1 (reloadWatch [fetchOn 0 0x006309ec, identityStore 0 0x0096cc74, reloadStore 0 0x0096cc76, fetchOn 0 0x006309f0]))
  mapM_ (\(label, resource, rows_) -> check ("a later copy store refuses after " ++ label ++ " closes the bracket")
      (not (settingsCompletesWith resource 0 1 (reloadWatch rows_))))
    [ ("an out-of-order store", 2, [fetchOn 0 0x006309ec, identityStore 0 0x0096cc76, reloadStore 0 0x0096cc74, fetchOn 0 0x006309f0])
    , ("a width-4 store", 2, [fetchOn 0 0x006309ec, wordStore, reloadStore 0 0x0096cc74, fetchOn 0 0x006309f0])
    , ("a skipped halfword", 3, [fetchOn 0 0x006309ec, identityStore 0 0x0096cc74, identityStore 0 0x0096cc78, reloadStore 0 0x0096cc76, fetchOn 0 0x006309f0]) ]
  let restoreCopy call changed = [fetchOn 1 call]
        ++ [if address == changed then reloadStore 1 address else identityStore 1 address | address <- [0x0096cc64, 0x0096cc66 .. 0x0096ce24]]
        ++ [fetchOn 1 0x00637ee8]
  check "the BACK restore admits its changed halfword inside a whole-block copy"
    (settingsCompletesWith 225 0 1 (reloadWatch (restoreCopy 0x00637ee4 0x0096ccd2)))
  check "the BACK restore admits a changed halfword at the block start"
    (settingsCompletesWith 225 0 1 (reloadWatch (restoreCopy 0x00637ee4 0x0096cc64)))
  check "the property-write reload call does not admit a whole-block copy's change before its target"
    (not (settingsCompletesWith 225 0 1 (reloadWatch (restoreCopy 0x006309ec 0x0096cc64))))
  let headerCopy call core = [fetchOn core call]
        ++ [if address == 0x0096cc72 then reloadStore core address else identityStore core address | address <- [0x0096cc64, 0x0096cc66 .. 0x0096cc72]]
        ++ [fetchOn core 0x0062fef4]
  check "the framed-pop setter header reload admits its final changed halfword"
    (settingsCompletesWith 8 0 1 (reloadWatch (headerCopy 0x0062fef0 0)))
  check "the body reload does not admit a changed header halfword"
    (not (settingsCompletesWith 8 0 1 (reloadWatch (headerCopy 0x006309ec 0))))
  check "the header reload does not admit a body halfword after its return"
    (not (settingsCompletesWith 9 0 2 (reloadWatch (headerCopy 0x0062fef0 0 ++ [reloadStore 0 0x0096cc74]))))
  -- The rows of an owned image: its byte copy stores words where both sides are aligned.
  let requestWith routine =
        let declared = modalBeginRequestJson scopedRequest
        in parseModalBeginRequest (set "lifetime" (set "settings_copy_stores" (settingsCopyStoresJson (copyStores routine)) (get "lifetime" declared)) declared)
      storeFrom pc width before value address = set "pc" (Number pc) (set "value" (Number value) (set "before" (array (map Number before))
        (cpu 0 address address width 100)))
      word pc = storeFrom pc 4 [0x20, 0x20, 0x20, 0x20]
      half pc = storeFrom pc 2 [0x20, 0x20]
      writesOf routine middle = do
        declared <- requestWith routine
        parseFinalModalWatch (reloadWatch ([fetchOn 0 0x006309ec] ++ middle ++ [fetchOn 0 0x006309f0])) >>= completedSettingsWrites declared
      stockWrites = writesOf stockCopy [half 0x00722134 0x2020 0x0096cc74, half 0x00722134 0xa9c9 0x0096cc76]
      ownedWrites = writesOf ownedCopy [word 0x007220cc 0xa9c92020 0x0096cc74]
      ownedHalfwords = writesOf ownedCopy [half 0x00722150 0x2020 0x0096cc74, half 0x00722150 0xa9c9 0x0096cc76]
      equalWrites left right = either (const False) (const True) (do { a <- left; b <- right; compareSettingsWrites a b })
  check "stock's reload stores are admitted for the stock copy" (fmap length stockWrites == Right 1)
  check "the owned copy's word store is admitted for the owned copy" (fmap length ownedWrites == Right 1)
  check "a word reload equals stock's halfword reload of the same bytes" (equalWrites stockWrites ownedWrites)
  check "the owned copy's halfword reload equals stock's" (equalWrites stockWrites ownedHalfwords)
  check "a word reload with one differing byte fails comparison"
    (not (equalWrites stockWrites (writesOf ownedCopy [word 0x007220cc 0xa8c92020 0x0096cc74])))
  check "a word reload that changes one more byte fails comparison"
    (not (equalWrites stockWrites (writesOf ownedCopy [word 0x007220cc 0xa9c92021 0x0096cc74])))
  mapM_ (\(label, result) -> check ("a settings reload refuses " ++ label) (isLeft result))
    [ ("stock's store PC in the owned copy", writesOf ownedCopy [half 0x00722134 0xa9c9 0x0096cc74])
    , ("the owned copy's store PC in stock", writesOf stockCopy [half 0x00722150 0xa9c9 0x0096cc74])
    , ("an owned load PC", writesOf ownedCopy [word 0x007220c8 0xa9c92020 0x0096cc74])
    , ("a declared store of another width", writesOf ownedCopy [half 0x007220cc 0xa9c9 0x0096cc74])
    , ("a word past the cursor", writesOf ownedCopy [word 0x007220cc 0xa9c92020 0x0096cc78])
    , ("a skipped word", writesOf ownedCopy [word 0x007220cc 0x20202020 0x0096cc74, word 0x007220d4 0xa9c92020 0x0096cc7c]) ]
  check "a fetch row beside a reload site refuses" (not (settingsCompletesWith 0 0 0 (reloadWatch [fetchOn 0 0x006309f4])))
  check "a reload call and return fetch pair without stores completes" (settingsCompletesWith 0 0 0 (reloadWatch [fetchOn 1 0x006309ec, fetchOn 1 0x006309f0]))
  let settingsWrite writer address value = object ["writer" .= (writer :: String), "instructions" .= (1 :: Int), "pc" .= (0x0062ff54 :: Word32)
        , "address" .= (address :: Word32), "size" .= (1 :: Int), "before" .= [0x20 :: Int], "value" .= (value :: Int)]
      sequenceOf writes_ = either error id (parseSettingsWrites (object ["schema" .= (2 :: Int), "writes" .= writes_]))
      stockSequence = sequenceOf [settingsWrite "setter" 0x0096ccca 0x21, settingsWrite "reload" 0x0096ccd2 0xc9]
  check "equal stock and owned settings sequences compare equal"
    (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "setter" 0x0096ccca 0x21, settingsWrite "reload" 0x0096ccd2 0xc9]) == Right ())
  check "a reordered owned settings sequence fails comparison"
    (isLeft (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "reload" 0x0096ccd2 0xc9, settingsWrite "setter" 0x0096ccca 0x21])))
  check "an extra owned settings write fails comparison"
    (isLeft (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "setter" 0x0096ccca 0x21, settingsWrite "reload" 0x0096ccd2 0xc9, settingsWrite "setter" 0x0096ccca 0x22])))
  check "a different owned settings value fails comparison"
    (isLeft (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "setter" 0x0096ccca 0x21, settingsWrite "reload" 0x0096ccd2 0xc8])))
  check "a missing owned reload write fails comparison"
    (isLeft (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "setter" 0x0096ccca 0x21])))
  check "the same store from another writer kind compares equal"
    (compareSettingsWrites stockSequence (sequenceOf [settingsWrite "setter" 0x0096ccca 0x21, settingsWrite "setter" 0x0096ccd2 0xc9]) == Right ())
  check "a schema1 settings sequence refuses"
    (isLeft (parseSettingsWrites (object ["schema" .= (1 :: Int), "writes" .= ([] :: [Value])])))
  let withoutSettings = filter (\span_ -> let (low,high) = watchRangeBounds span_ in not (low <= 0x96cc64 && 0x96ce26 <= high)) expectedWrites
      incompleteWatch = watch withoutSettings writes
  check "array audit requires settings and all other expected write classes" $
    isLeft (checkLifetimeArrayAudit request (Right incompleteWatch) (parseFinalModalWatch incompleteWatch))
  wrongCount <- either error pure (parseModalReport permitLimit (set "lifetime" (set "publication_count" (Number 224) exactReceipt) clean))
  check "completed receipt count must match source vector" (isLeft (checkCompletedModalLifetime request audit finalFull wrongCount))
  let shortWatch = watch expectedWrites (drop 1 writes)
  finalShort <- either error pure (parseFinalModalWatch shortWatch)
  check "report summary must describe the final watch rows" (isLeft (checkCompletedModalLifetime request audit finalShort report))
  missingRow <- either error pure (parseModalReport permitLimit (set "watch" (withoutRecords shortWatch) clean))
  check "accepted receipt counts cannot exceed raw write rows" (isLeft (checkCompletedModalLifetime request audit finalShort missingRow))
  wrongAudit <- either error pure (parseModalReport permitLimit (set "lifetime" (set "audited_writes" (Number 1) exactReceipt) clean))
  check "mutable array audit count must match the raw writer summary" (isLeft (checkCompletedModalLifetime request audit finalFull wrongAudit))
  missingContext <- either error pure (parseModalReport permitLimit (set "context_source_spans" (Number 0) (set "enabled" (Bool True) clean)))
  check "begin acknowledgement must bind the exact context source count" (isLeft (checkModalBegin request missingContext))
  let vfpOwnerRow = set "pc" (Number 0x42440) (set "value" (Number 7) (set "before" (array (replicate 4 (Number 0xff)))
        (cpu 0 0x4dad4 0x4dad4 4 500)))
      vfpWatch = watch expectedWrites (writes ++ [vfpOwnerRow])
  vfpAudit <- either error pure (checkLifetimeArrayAudit request (Right vfpWatch) (parseFinalModalWatch vfpWatch))
  finalVfp <- either error pure (parseFinalModalWatch vfpWatch)
  vfpCounted <- either error pure (parseModalReport permitLimit (set "watch" (withoutRecords vfpWatch)
    (set "lifetime" (set "checked_vfp_owner_writes" (Number 1) exactReceipt) clean)))
  check "a counted lazy-VFP owner store accounts for its raw write row" (checkCompletedModalLifetime request vfpAudit finalVfp vfpCounted == Right ())
  vfpUncounted <- either error pure (parseModalReport permitLimit (set "watch" (withoutRecords vfpWatch) clean))
  check "an uncounted lazy-VFP owner write row refuses" (isLeft (checkCompletedModalLifetime request vfpAudit finalVfp vfpUncounted))
  let withoutVfpCounter = case exactReceipt of Object fields -> Object (KM.delete "checked_vfp_owner_writes" fields); other -> other
  check "lifetime receipt requires its lazy-VFP owner counter"
    (isLeft (parseModalReport permitLimit (set "lifetime" withoutVfpCounter clean)))
 where
  values (Array entries) = foldr (:) [] entries
  values _ = []
  pair span_ = let (low,high) = watchRangeBounds span_ in [low,high]
