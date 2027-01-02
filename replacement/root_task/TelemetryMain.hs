{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM, unless)
import Data.Aeson (FromJSON(..), Key, Object, Value, eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser)
import Data.Bits (clearBit, testBit, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy.Char8 as L
import Data.Int (Int32)
import Data.List (stripPrefix)
import qualified Data.Map.Strict as M
import Data.Word (Word16, Word32, Word64)
import qualified FujiAF.Host as H
import qualified FujiAF.UpdateContainer as U
import qualified Emulation.Sha256 as SHA
import Numeric (readHex, showHex)
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.RootTask.BoundaryReceipt as Boundary
import qualified Replacement.RootTask.Rtb3Receipt as Rtb3
import qualified Replacement.RootTask.Rtb4GuardReceipt as Guard
import qualified Replacement.RootTask.Rtb4Receipt as Rtb4
import qualified Replacement.RootTask.RtbWire as Wire
import qualified Replacement.Trace.Layout as T
import System.Environment (getArgs)
import System.FilePath ((</>))
import Task60Publication (Copies(..), decodeColdTask60, decodePostedTask60)
import Text.Read (readMaybe)

newtype RootSite = RootSite Word16 deriving (Eq)
newtype TargetPc = TargetPc Word32 deriving (Eq)
newtype ContinuationPc = ContinuationPc Word32
newtype ReturnedR0 = ReturnedR0 Word32

data Entry = Entry RootSite TargetPc ContinuationPc
data Call = Returned Entry ReturnedR0 | InFlight Entry

data Link = Link { traceBase :: Word32, buildId :: Word32 }
instance FromJSON Link where
  parseJSON = withObject "Root trace link" $ \o -> Link <$> o .: "trace_address" <*> o .: "build_id"

newtype Rtb3Build = Rtb3Build Word32
newtype Rtb4Build = Rtb4Build Word32
newtype Rtb4Challenge = Rtb4Challenge B.ByteString
newtype ImageDigest = ImageDigest String
data Rtb4Link = Rtb4Link Rtb4Build Rtb4Challenge ImageDigest ImageDigest ImageDigest
newtype UnguardedRtb4Link = UnguardedRtb4Link Rtb4Link
data GuardedRtb4Link = GuardedRtb4Link Rtb4Link ImageDigest
data Rtb4Image = Rtb4Image Word32 B.ByteString B.ByteString

data Rtb3Link = Rtb3Link Rtb3Build B.ByteString

instance FromJSON Rtb3Link where
  parseJSON = withObject "RTB3 staged link" $ \o -> do
    build <- Rtb3Build <$> o .: "build_id"
    encoded <- o .: "challenge_hex"
    challenge <- either fail pure (decodeChallenge encoded)
    pure (Rtb3Link build challenge)

instance FromJSON Rtb4Link where
  parseJSON = withObject "RTB4 staged link" $ \o -> do
    build <- Rtb4Build <$> o .: "build_id"
    encoded <- o .: "challenge_hex"
    challenge <- either fail pure (decodeChallenge encoded)
    markerPolicy <- o .: "marker_policy"
    unless (markerPolicy == ("retained-stock-void" :: String))
      (fail "RTB4 staged link has a different marker policy")
    Rtb4Link build (Rtb4Challenge challenge)
      <$> imageDigest o "ffboot_sha256" <*> imageDigest o "ffsys_sha256" <*> imageDigest o "body_sha256"

imageDigest :: Object -> Key -> Parser ImageDigest
imageDigest o field = do
  text <- o .: field
  if length text == 64 && all (`elem` ("0123456789abcdef" :: String)) text
    then pure (ImageDigest text)
    else fail "RTB4 staged link has an invalid image digest"

instance FromJSON UnguardedRtb4Link where
  parseJSON value = withObject "unguarded RTB4 staged link" unguarded value
    where
      unguarded o
        | KM.member "guard_abi_revision" o = fail "guarded RTB4 needs the guard receipt decoder"
        | otherwise = UnguardedRtb4Link <$> parseJSON value

instance FromJSON GuardedRtb4Link where
  parseJSON value = withObject "guarded RTB4 staged link" parseGuard value
    where
      parseGuard o = do
        let match field expected = do
              actual <- o .: field
              unless (actual == (expected :: Word32)) (fail "RTB4 guard ABI or placement differs")
        match "guard_abi_revision" 1
        match "guard_base" 0x00acb400
        match "guard_extent_bytes" 0x4400
        match "guard_lanes_address" 0x00acf000
        match "guard_lane_bytes" 512
        GuardedRtb4Link <$> parseJSON value <*> imageDigest o "guard_sha256"

decodeChallenge :: String -> Either String B.ByteString
decodeChallenge text
  | length text /= 32 = Left "RTB3 challenge is not 16 bytes"
  | otherwise = B.pack <$> go text
  where
    go [] = Right []
    go (a : b : remaining) = case readHex [a, b] of
      [(byte, "")] -> (byte :) <$> go remaining
      _ -> Left "RTB3 challenge contains a non-hex byte"
    go _ = Left "RTB3 challenge has an incomplete byte"

data Refusal = WrongExtent | WrongHeader | Uncommitted | Loss | WrongInit | WrongRecord | Unpaired
  deriving (Show)

data Capture = NotInitialized | Initialized [Call]

rootContext :: Word32
rootContext = 104

parseEntry :: T.Record -> Either Refusal Entry
parseEntry r
  | T.kindFromByte (T.recordKindByte r) == Just T.RetainedEnter
    && fromIntegral (T.recordContext r) == rootContext
    && T.recordSite r > 0 && T.recordSite r <= 27 =
      Right (Entry (RootSite (T.recordSite r)) (TargetPc (T.recordWord0 r)) (ContinuationPc (T.recordWord1 r)))
  | otherwise = Left WrongRecord

calls :: [T.Record] -> Either Refusal [Call]
calls [] = Right []
calls (entry : rest) = do
  opened@(Entry site target _) <- parseEntry entry
  case rest of
    [] -> Right [InFlight opened]
    ret : remaining
      | T.kindFromByte (T.recordKindByte ret) == Just T.RetainedReturn
        && fromIntegral (T.recordContext ret) == rootContext && RootSite (T.recordSite ret) == site
        && TargetPc (T.recordWord0 ret) == target -> (Returned opened (ReturnedR0 (T.recordWord1 ret)) :) <$> calls remaining
      | otherwise -> Left Unpaired

decode :: Link -> B.ByteString -> Either Refusal Capture
decode link bytes = do
  unless (B.length bytes == T.traceBytes) (Left WrongExtent)
  if B.all (== 0) bytes then pure NotInitialized else do
    header <- either (const (Left WrongHeader)) Right (T.parseHeader bytes)
    unless (T.headerBase header == traceBase link && T.headerBuildId header == buildId link && T.headerClockSource header == 0x57304b54
      && T.headerClockHz header == 100 && T.headerClockModulus header == 0 && null (T.headerHalts header)) (Left WrongHeader)
    let slice at count = B.take count (B.drop at bytes)
        statuses = T.parseStatuses (B.drop T.statusOffset bytes)
        getRecord at = T.parseRecord (slice at T.recordBytes)
        cleanStatus status = all (== 0) [T.keepDropped status, T.wrapWritten status, T.wrapActive status,
          T.panics status, T.preInitDropped status, T.unmaskedCalls status, T.rejectedCalls status,
          T.storageUntrusted status, T.storageSite status, T.storageCommand status, T.storageDetail status,
          T.storageClock status, T.refusalCommitted status] && T.milestones status == 1
        initAt core = getRecord (T.keepOffset core) == T.Record (T.headerInitClock header) 0 10 0 0 (fromIntegral core)
        claimed = map T.keepClaimed statuses
        cleanRecords core n = B.all (== 0) (slice (T.keepOffset core + n * T.recordBytes) (T.coreStride - n * T.recordBytes))
    unless (claimed == map T.keepCommitted statuses && all (<= fromIntegral T.keepCapacity) claimed) (Left Uncommitted)
    unless (all cleanStatus statuses && B.all (== 0) (slice T.panicOffset (T.coreOffset - T.panicOffset))
      && B.all (== 0) (B.drop T.censusOffset bytes)) (Left Loss)
    case claimed of
      [count, 1] | count >= 1 && initAt 0 && initAt 1 -> do
        let n = fromIntegral count
        unless (cleanRecords 0 n && cleanRecords 1 1) (Left Uncommitted)
        Initialized <$> calls [getRecord (T.keepOffset 0 + i * T.recordBytes) | i <- [1 .. n - 1]]
      _ -> Left WrongInit

callValue :: Call -> Value
callValue call = case call of
  Returned entry (ReturnedR0 r0) -> value entry (Just r0)
  InFlight entry -> value entry Nothing
  where
    value :: Entry -> Maybe Word32 -> Value
    value (Entry (RootSite site) (TargetPc target) (ContinuationPc resume)) result = object
      ["site" .= site, "target" .= target, "continuation" .= resume, "returned_r0" .= result]

data Registration
  = EmptyRegistration
  | RegistrationIntent Word32
  | RegistrationReturned Int32 Int32 Word32 Word32

decodeRegistration :: B.ByteString -> Either Refusal Registration
decodeRegistration bytes = do
  unless (B.length bytes == 32) (Left WrongExtent)
  let w n = T.word32At bytes (n * 4)
  unless (w 1 == 1 && w 2 == 0x69d298 && w 7 == 0) (Left WrongHeader)
  case w 0 of
    0 | all ((== 0) . w) [3 .. 6] -> Right EmptyRegistration
    1 -> Right (RegistrationIntent (w 5))
    2 -> Right (RegistrationReturned (fromIntegral (w 3)) (fromIntegral (w 4)) (w 5) (w 6))
    _ -> Left WrongRecord

registrationValue :: Registration -> Value
registrationValue capture = object ("call_site" .= (0x69d298 :: Word32) : case capture of
  EmptyRegistration -> ["state" .= ("empty" :: String)]
  RegistrationIntent entered -> ["state" .= ("intent" :: String), "entered_tick" .= entered, clock]
  RegistrationReturned status token entered returned ->
    ["state" .= ("returned" :: String), "raw_status" .= status, "raw_token" .= token,
     "entered_tick" .= entered, "returned_tick" .= returned, clock])
  where clock = "clock" .= ("core0-kernel-tick" :: String)

data RootPhase
  = EmptyRoot | EnteredRoot | CreatingResources | ResourceLoopReturned | CheckingInitA | InitARefused
  | CheckingInitB | InitBRefused | AlternateStartup | Registering | RegistrationDone
  | CleanupRequested | CleanupReturned
  deriving (Eq, Ord, Enum, Bounded)

phaseName :: RootPhase -> String
phaseName EmptyRoot = "empty"
phaseName EnteredRoot = "entered"
phaseName CreatingResources = "creating-resources"
phaseName ResourceLoopReturned = "resource-loop-returned"
phaseName CheckingInitA = "checking-init-a"
phaseName InitARefused = "init-a-refused"
phaseName CheckingInitB = "checking-init-b"
phaseName InitBRefused = "init-b-refused"
phaseName AlternateStartup = "alternate-startup"
phaseName Registering = "registering"
phaseName RegistrationDone = "registration-returned"
phaseName CleanupRequested = "cleanup-requested"
phaseName CleanupReturned = "cleanup-returned"

decodeMilestones :: B.ByteString -> Either Refusal Value
decodeMilestones bytes = do
  unless (B.length bytes == 64) (Left WrongExtent)
  let w n = T.word32At bytes (n * 4)
      signed n = fromIntegral (w n) :: Int32
      count = w 4
      failures = w 5
      firstId = w 6
  unless (w 1 == 1 && w 13 == 0) (Left WrongHeader)
  unless (w 0 <= fromIntegral (fromEnum (maxBound :: RootPhase))) (Left WrongRecord)
  let phase = toEnum (fromIntegral (w 0)) :: RootPhase
  unless (count <= 97 && failures <= count
    && (if failures == 0 then firstId == 0 && w 7 == 0 else firstId > 0 && firstId <= count && w 7 /= 0)
    && (phase < ResourceLoopReturned || count == 97)
    && (phase >= CreatingResources || count == 0)
    && (phase /= EmptyRoot || all ((== 0) . w) [2 .. 15])
    && (phase /= InitARefused || w 8 /= 0)
    && (phase /= InitBRefused || w 9 /= 0)
    && w 14 <= 1 && (w 14 == 0 || phase >= Registering)) (Left WrongRecord)
  pure (object
    [ "phase" .= phaseName phase
    , "clock" .= ("core0-kernel-tick" :: String)
    , "entered_tick" .= if phase == EmptyRoot then Nothing else Just (w 2)
    , "phase_tick" .= if phase == EmptyRoot then Nothing else Just (w 3)
    , "resource_returns" .= count
    , "resource_failures" .= failures
    , "first_resource_failure" .= if failures == 0 then Nothing
        else Just (object ["id" .= firstId, "raw_status" .= signed 7])
    , "init_a_status" .= if phase < InitARefused then Nothing else Just (signed 8)
    , "init_b_status" .= if phase < InitBRefused then Nothing else Just (signed 9)
    , "registration" .= if phase < RegistrationDone then Nothing
        else Just (object ["raw_status" .= signed 10, "raw_token" .= signed 11])
    , "cleanup_status" .= if phase /= CleanupReturned then Nothing else Just (signed 12)
    , "callback_entered_tick" .= if w 14 == 0 then Nothing else Just (w 15)
    ])

data UiPhase = UiEmpty | UiEntered | AvReturned | ControllerReturned | FirstNormalPumped
  deriving (Bounded, Enum, Eq, Ord)

uiPhaseName :: UiPhase -> String
uiPhaseName phase = case phase of
  UiEmpty -> "empty"
  UiEntered -> "entered"
  AvReturned -> "av-returned"
  ControllerReturned -> "controller-returned"
  FirstNormalPumped -> "first-normal-pumped"

data NormalReceive = NormalNotIssued | NormalInFlight Word32 | NormalReturned Word32 | NormalCapped

normalReceiveValue :: NormalReceive -> Value
normalReceiveValue current = object (case current of
  NormalNotIssued -> ["state" .= ("not-issued" :: String)]
  NormalInFlight ordinal -> ["state" .= ("in-flight" :: String), "ordinal" .= ordinal]
  NormalReturned ordinal -> ["state" .= ("returned" :: String), "ordinal" .= ordinal]
  NormalCapped -> ["state" .= ("capped" :: String), "ordinal" .= (64 :: Word32)])

decodeStartupReceipt :: B.ByteString -> Either Refusal Value
decodeStartupReceipt bytes = do
  unless (B.length bytes == 64) (Left WrongExtent)
  let w i = T.word32At bytes (i * 4)
      raw i = fromIntegral (w i) :: Int32
      stage = clearBit (w 0) 31
      rejected = testBit (w 0) 31
      checks = [3,5,6,7,8,9,10,12,13,14,15]
      present when value = if when then Just value else Nothing
      future when indices = unless (when || all ((==0) . w) indices) (Left Uncommitted)
  unless (w 1 == 1) (Left WrongHeader)
  unless (stage <= 16 && (not rejected || stage `elem` checks) && rejected == (w 6 /= 0)) (Left WrongRecord)
  future (stage >= 1) [2]
  future (stage >= 2) [3]
  future (stage >= 4) [4]
  future (stage >= 11) [5]
  future (stage == 16) [7]
  ui <- case [phase | phase <- [minBound .. maxBound], fromIntegral (fromEnum phase) == w 8] of
    [phase] -> Right phase
    _ -> Left WrongRecord
  let seqNumber = w 10
      normal
        | seqNumber == 0 = NormalNotIssued
        | seqNumber == 128 = NormalCapped
        | odd seqNumber = NormalInFlight (seqNumber `div` 2 + 1)
        | otherwise = NormalReturned (seqNumber `div` 2)
  unless (seqNumber <= 128 && (seqNumber == 0 || ui >= ControllerReturned)
    && (seqNumber <= 2 || ui == FirstNormalPumped)
    && (ui /= FirstNormalPumped || seqNumber >= 2)) (Left WrongRecord)
  future (ui >= AvReturned) [9]
  future (seqNumber >= 1) [11]
  future (seqNumber >= 2) [12]
  future (seqNumber >= 2 && w 12 == 0) [13,14]
  future (ui == FirstNormalPumped) [15]
  pure (object
    [ "clock" .= ("core0-kernel-tick" :: String)
    , "initializer" .= object
      [ "stage" .= stage
      , "entered_tick" .= present (stage >= 1) (w 2)
      , "command7_raw" .= present (stage >= 2) (raw 3)
      , "settings_raw" .= present (stage >= 4) (raw 4)
      , "task43_raw" .= present (stage >= 11) (raw 5)
      , "successful_checks" .= length (filter (if rejected then (< stage) else (<= stage)) checks)
      , "rejected_raw" .= present rejected (raw 6)
      , "leaving_raw" .= present (stage == 16) (raw 7)
      ]
    , "task1" .= object
      [ "phase" .= uiPhaseName ui
      , "av_submit_raw" .= present (ui >= AvReturned) (raw 9)
      , "normal_sequence" .= seqNumber
      , "current_normal_receive" .= normalReceiveValue normal
      , "first_normal_receive" .= present (seqNumber >= 1) (object
        [ "issue_tick" .= w 11
        , "raw_status" .= present (seqNumber >= 2) (raw 12)
        , "command" .= present (seqNumber >= 2 && w 12 == 0) (w 13)
        , "argument" .= present (seqNumber >= 2 && w 12 == 0) (w 14)
        , "pump_raw" .= present (ui == FirstNormalPumped) (raw 15)
        ])
      ]
    ])

readRtb4Image :: Rtb4Link -> FilePath -> FilePath -> IO Rtb4Image
readRtb4Image (Rtb4Link (Rtb4Build build) (Rtb4Challenge nonce)
  (ImageDigest expectedBoot) (ImageDigest expectedSys) (ImageDigest expectedBody)) bootPath sysPath = do
  boot <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  let digest = SHA.sha256Hex . SHA.sha256
  unless (digest boot == expectedBoot && digest sys == expectedSys
    && digest (B.take 0x7460 (B.drop 0x00aca420 boot)) == expectedBody)
    (H.failH "RTB4 staged FFBOOT, FFSYS or body differs from its manifest")
  unless (U.word32At boot 0x00aca400 == Layout.recordMagic
    && U.word32At boot 0x00aca404 == Layout.imageBase
    && U.word32At boot 0x00aca408 == 0x7480
    && U.word32At boot 0x00aca410 == build
    && U.word32At boot 0x00aca414 == 0x00ad1880
    && U.word32At boot 0x00aca418 == 0x00ad1880
    && B.take 16 (B.drop 0x00acffe0 boot) == nonce)
    (H.failH "RTB4 staged bank identity or challenge differs")
  pure (Rtb4Image build nonce boot)

readGuardedRtb4Image :: FilePath -> FilePath -> FilePath -> IO Rtb4Image
readGuardedRtb4Image staged bootPath sysPath = do
  GuardedRtb4Link link (ImageDigest expectedGuard) <- H.readRegular 65536 staged
    >>= either H.failH pure . eitherDecodeStrict'
  image@(Rtb4Image _ _ boot) <- readRtb4Image link bootPath sysPath
  unless (SHA.sha256Hex (SHA.sha256 (B.take 0x4400 (B.drop 0x00acb400 boot))) == expectedGuard)
    (H.failH "RTB4 linked guard differs from its manifest")
  pure image

hexAddress :: Word32 -> String
hexAddress address = let digits = showHex address "" in replicate (8 - length digits) '0' ++ digits

rtb4Capture :: FilePath -> Word32 -> Int -> IO B.ByteString
rtb4Capture directory address extent = do
  let filename = "000-" ++ hexAddress address ++ ".bin"
  bytes <- H.readRegular extent (directory </> filename)
  unless (B.length bytes == extent) (H.failH ("RTB4 USB window differs at " ++ filename))
  pure bytes

data GuardedWindow = RootWindow !Wire.Window | GuardWindow !Guard.Window

guardedWindows :: [GuardedWindow]
guardedWindows = map RootWindow (Wire.identityWindows ++ Wire.readWindows)
  ++ map GuardWindow Guard.readWindows ++ [RootWindow Wire.clockWindow]

windowCoordinates :: GuardedWindow -> (Word32, Int)
windowCoordinates (RootWindow w) = (Wire.windowAddress w, Wire.windowLength w)
windowCoordinates (GuardWindow w) = (Guard.windowAddress w, Guard.windowLength w)

windowPurpose :: GuardedWindow -> String
windowPurpose (RootWindow w) = show (Wire.windowRole w)
windowPurpose (GuardWindow w) = show (Guard.windowRole w)

guardedRtb4Plan :: Value
guardedRtb4Plan = object ["windows" .= zipWith planWindow [0 :: Int ..] guardedWindows]
  where
    planWindow index window =
      let (address, extent) = windowCoordinates window
      in object ["index" .= index, "address" .= ("0x" ++ hexAddress address)
                , "length" .= extent, "purpose" .= windowPurpose window]

data ReadRamEvent
  = Prepared !String | StageComplete !String | Identity !String | PassZero
  | RamRead !String | CloseReply | ReadComplete !String | Uncertain
  deriving (Eq)

journalEvent :: C.ByteString -> Either String (Maybe ReadRamEvent)
journalEvent line = case readMaybe (C.unpack line) of
  Just (1 :: Int, "camera" :: String, _ :: String, kind :: String, body :: String) -> case kind of
    "prepared" -> pure (Just (Prepared body))
    "stage-complete" | body `elem` ["init", "list", "open", "claim", "release", "close", "exit", "borrow-attachment"] ->
      pure (Just (StageComplete body))
    "identity" -> pure (Just (Identity body))
    "pass-start"
      | Just clock <- stripPrefix "pass=0;clock-ns=" body
      , Just (_ :: Word64) <- readMaybe clock -> pure (Just PassZero)
      | otherwise -> Left "RTB4 journal has an unexpected pass"
    "ram-read" -> pure (Just (RamRead body))
    "close-reply" -> pure (Just CloseReply)
    "read-ram-complete-stock-unverified" -> pure (Just (ReadComplete body))
    "session-uncertain" -> pure (Just Uncertain)
    _ -> pure Nothing
  _ -> Left "invalid RTB4 journal record"

type ReadWindow = Word32 -> Int -> IO B.ByteString

readNormalArchive :: FilePath -> IO (ReadWindow, String)
readNormalArchive directory = do
  journal <- H.readRegular (1024 * 1024) (directory </> "journal.v1")
  unless (C.isSuffixOf "\n" journal) (H.failH "RTB4 journal ends in an incomplete record")
  events <- either H.failH pure (traverse journalEvent (C.lines journal))
  captures <- forM (zip [0 :: Int ..] guardedWindows) $ \(index, window) -> do
    let (address, extent) = windowCoordinates window
    bytes <- rtb4Capture (directory </> "ram") address extent
    let row = "pass=0;index=" ++ show index ++ ";address=0x" ++ hexAddress address
           ++ ";length=" ++ show extent ++ ";purpose=" ++ windowPurpose window
           ++ ";sha256=" ++ SHA.sha256Hex (SHA.sha256 bytes)
    pure ((address, bytes), RamRead row)
  let count = show (length guardedWindows)
      expected acquire release = [Prepared ("read-ram;windows=" ++ count ++ ";passes=1;interval-ms=0;read-requests=" ++ count ++ ";writes=none")]
        ++ map StageComplete acquire
        ++ [Identity "X-M1", PassZero] ++ map snd captures ++ [CloseReply]
        ++ map StageComplete release
        ++ [ReadComplete (count ++ " read requests;passes=1;no write sent")]
      ordered = [event | Just event <- events]
      discovered = expected ["init", "list", "open", "claim"] ["release", "close", "exit"]
      leased = expected ["borrow-attachment"] []
  unless (ordered == discovered || ordered == leased)
    (H.failH "RTB4 journal differs from the ordered single-pass archive")
  let windows = M.fromList (map fst captures)
      readWindow address extent = case M.lookup address windows of
        Just bytes | B.length bytes == extent -> pure bytes
        _ -> H.failH "RTB4 archive window is outside the guarded plan"
  pure (readWindow, SHA.sha256Hex (SHA.sha256 journal))

decodeRtb4Read :: Rtb4Image -> ReadWindow -> IO (Rtb4.Receipt, Word32)
decodeRtb4Read (Rtb4Image build nonce boot) readWindow = do
  let capture w = readWindow (Wire.windowAddress w) (Wire.windowLength w)
  mapM_ (\w -> do
    bytes <- capture w
    let address = Wire.windowAddress w .&. 0x3fffffff
        expected = B.take (Wire.windowLength w) (B.drop (fromIntegral address) boot)
    unless (bytes == expected) (H.failH ("RTB4 identity window differs: " ++ show (Wire.windowRole w))))
    Wire.identityWindows
  live <- capture Wire.clockWindow
  case Wire.readWindows of
    highWindow : remainder | length remainder == 53 -> do
      let (lowChunks, rest) = splitAt 26 remainder
          (highChunks, lowWindows) = splitAt 26 rest
      lowWindow <- case lowWindows of
        [window] -> pure window
        _ -> H.failH "RTB4 receipt plan moved its final header"
      highHeader <- capture highWindow
      lowRows <- B.concat <$> traverse capture lowChunks
      highRows <- B.concat <$> traverse capture highChunks
      lowHeader <- capture lowWindow
      receipt <- either (H.failH . show) pure (Rtb4.decode build nonce highHeader lowRows highRows lowHeader)
      pure (receipt, U.word32At live 0)
    _ -> H.failH "RTB4 receipt plan moved its first header"

decodeGuardedRead :: Rtb4Image -> ReadWindow -> IO (Rtb4.Receipt, Guard.Receipt, Word32)
decodeGuardedRead image readWindow = do
  (root, tick) <- decodeRtb4Read image readWindow
  samples <- traverse (\w -> readWindow (Guard.windowAddress w) (Guard.windowLength w)) Guard.readWindows
  receipt <- either (H.failH . show) pure (Guard.samplesFromReads samples >>= Guard.decode)
  pure (root, receipt, tick)

guardedReport :: Rtb4.Receipt -> Guard.Receipt -> Word32 -> [(Key, Value)] -> Value
guardedReport root guard tick extra = object
  (["receipt" .= Rtb4.receiptValue root, "guard_receipt" .= Guard.receiptValue guard, "usb_tick" .= tick] ++ extra)

main :: IO ()
main = getArgs >>= \args -> case args of
  ["rtb3-plan"] -> L.putStrLn (encode Rtb3.readPlanValue)
  ["rtb4-plan"] -> L.putStrLn (encode Rtb4.readPlanValue)
  ["rtb4-guard-plan", staged, bootPath, sysPath] -> do
    _ <- readGuardedRtb4Image staged bootPath sysPath
    L.putStrLn (encode guardedRtb4Plan)
  ["rtb4-guard", staged, bootPath, sysPath, directory] -> do
    image <- readGuardedRtb4Image staged bootPath sysPath
    (root, receipt, tick) <- decodeGuardedRead image (rtb4Capture directory)
    unless (Rtb4.stop root == Rtb4.CleanupIntent || Rtb4.stop root == Rtb4.CleanupReturned)
      (H.failH "guarded RTB4 Root receipt did not reach cleanup")
    L.putStrLn (encode (guardedReport root receipt tick []))
  ["rtb4-guard-normal", staged, bootPath, sysPath, directory] -> do
    image <- readGuardedRtb4Image staged bootPath sysPath
    (readWindow, journalDigest) <- readNormalArchive directory
    (root, receipt, tick) <- decodeGuardedRead image readWindow
    unless (Rtb4.normalCleanup root) (H.failH "RTB4 Root receipt differs from normal cleanup")
    unless (Guard.normalBoot receipt) (H.failH "RTB4 guard receipt differs from normal boot")
    L.putStrLn (encode (guardedReport root receipt tick
      ["scope" .= ("NormalJournalArchive" :: String), "journal_sha256" .= journalDigest]))
  ["task60-posted-publication", env, ids] -> do
    envelopes <- H.readRegular 216 env
    publications <- H.readRegular 36 ids
    result <- either (H.failH . show) pure (decodePostedTask60 envelopes publications)
    L.putStrLn (encode result)
  ["task60-cold-publication", envLo, envHi, idsLo, idsHi, latchLo, latchHi, callsLo, callsHi] -> do
    let copies size lo hi = Copies <$> H.readRegular size lo <*> H.readRegular size hi
    envelopes <- copies 216 envLo envHi
    ids <- copies 36 idsLo idsHi
    latches <- copies 36 latchLo latchHi
    deadlineCalls <- copies 4 callsLo callsHi
    result <- either (H.failH . show) pure (decodeColdTask60 envelopes ids latches deadlineCalls)
    L.putStrLn (encode result)
  ["startup-receipt", capture] -> do
    bytes <- H.readRegular 64 capture
    result <- either (H.failH . show) pure (decodeStartupReceipt bytes)
    L.putStrLn (encode result)
  ["boundary", low, high] -> do
    lo <- H.readRegular Boundary.receiptBytes low
    hi <- H.readRegular Boundary.receiptBytes high
    result <- either (H.failH . show) pure (Boundary.decodeBoundary lo hi)
    L.putStrLn (encode (Boundary.receiptValue result))
  ["rtb3", staged, captureDir] -> do
    Rtb3Link (Rtb3Build build) nonce <- H.readRegular 65536 staged
      >>= either H.failH pure . eitherDecodeStrict'
    let capture window = do
          let address = Rtb3.windowAddress window
              digits = showHex address ""
              filename = "000-" ++ replicate (8 - length digits) '0' ++ digits ++ ".bin"
              extent = Rtb3.windowLength window
          bytes <- H.readRegular extent (captureDir </> filename)
          unless (B.length bytes == extent) (H.failH ("RTB3 USB window differs at " ++ filename))
          pure bytes
    bank <- capture (Rtb3.Window 0x40aca400 32 Rtb3.BankIdentity)
    live <- capture (Rtb3.Window 0x400c0800 4 Rtb3.UsbClock)
    unless (U.word32At bank 0 == Layout.recordMagic && U.word32At bank 4 == Layout.imageBase
      && U.word32At bank 8 == 0x7480 && U.word32At bank 16 == build
      && U.word32At bank 20 == 0x00ad1880 && U.word32At bank 24 == 0x00ad1880)
      (H.failH "RTB3 bank identity differs from its staged link")
    case Rtb3.readWindows of
      highWindow : remainder | length remainder == 53 -> do
        let (lowChunks, rest) = splitAt 26 remainder
            (highChunks, lowWindows) = splitAt 26 rest
        lowWindow <- case lowWindows of
          [window] -> pure window
          _ -> H.failH "RTB3 receipt plan moved its final header"
        highHeader <- capture highWindow
        lowRows <- B.concat <$> traverse capture lowChunks
        highRows <- B.concat <$> traverse capture highChunks
        lowHeader <- capture lowWindow
        result <- either (H.failH . show) pure (Rtb3.decode build nonce highHeader lowRows highRows lowHeader)
        L.putStrLn (encode (object ["receipt" .= Rtb3.receiptValue result, "usb_tick" .= U.word32At live 0]))
      _ -> H.failH "RTB3 receipt plan moved its first header"
  ["rtb4", staged, bootPath, sysPath, captureDir] -> do
    UnguardedRtb4Link link <- H.readRegular 65536 staged >>= either H.failH pure . eitherDecodeStrict'
    image <- readRtb4Image link bootPath sysPath
    (receipt, tick) <- decodeRtb4Read image (rtb4Capture captureDir)
    L.putStrLn (encode (object ["receipt" .= Rtb4.receiptValue receipt, "usb_tick" .= tick]))
  ["milestones", capture] -> do
    bytes <- H.readRegular 64 capture
    result <- either (H.failH . show) pure (decodeMilestones bytes)
    L.putStrLn (encode result)
  ["registration", capture] -> do
    bytes <- H.readRegular 32 capture
    result <- either (H.failH . show) pure (decodeRegistration bytes)
    L.putStrLn (encode (registrationValue result))
  [manifest, capture] -> do
    link <- H.readRegular 65536 manifest >>= either H.failH pure . eitherDecodeStrict'
    bytes <- H.readRegular (fromIntegral T.traceBytes) capture
    result <- either (H.failH . show) pure (decode link bytes)
    L.putStrLn (encode (case result of
      NotInitialized -> object ["initialized" .= False]
      Initialized events -> object ["initialized" .= True, "calls" .= map callValue events]))
  _ -> H.failH "usage: root-telemetry-check (STAGED_JSON TRACE_BIN | registration RECORD_BIN | milestones RECORD_BIN | boundary RECORD_LO RECORD_HI | rtb3-plan | rtb3 STAGED_JSON READ_RAM_DIR | rtb4-plan | rtb4 STAGED_JSON STAGED_FFBOOT STAGED_FFSYS READ_RAM_DIR | rtb4-guard-plan STAGED_JSON STAGED_FFBOOT STAGED_FFSYS | rtb4-guard STAGED_JSON STAGED_FFBOOT STAGED_FFSYS READ_RAM_DIR | rtb4-guard-normal STAGED_JSON STAGED_FFBOOT STAGED_FFSYS READ_ARCHIVE_DIR | startup-receipt RECORD_BIN | task60-posted-publication ENVELOPES IDS | task60-cold-publication ENVELOPES_LO ENVELOPES_HI IDS_LO IDS_HI LATCHES_LO LATCHES_HI CALLS_LO CALLS_HI)"
