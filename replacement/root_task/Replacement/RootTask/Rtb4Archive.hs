{-# LANGUAGE OverloadedStrings #-}
module Replacement.RootTask.Rtb4Archive
  ( readUnguardedRtb4Image, readGuardedRtb4Image, rtb4Capture, guardedRtb4Plan
  , decodeRtb4Read, decodeGuardedRead, guardedReport, guardedNormalReport, guardedFreezeReport
  , ReviewedGuardedImage, prepareReviewedGuardedImage, AcceptedGuardedArchive, acceptedGuardedArchive, guardedArchiveIdentity
  ) where

import Control.Exception (catch)
import Control.Monad (forM, forM_, unless)
import Data.Aeson (FromJSON(..), Key, Object, Value, eitherDecodeStrict', object, withObject, (.:), (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Aeson.Types (Parser)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (isPrefixOf, stripPrefix)
import qualified Data.Map.Strict as M
import Data.Word (Word32, Word64)
import qualified Emulation.Sha256 as SHA
import FujiAF.BodyBStockArchive (LeasedRamCapture(..), verifyLeasedXm1Capture)
import FujiAF.Broker (BrokerFailure(..))
import qualified FujiAF.Host as H
import FujiAF.ReadRam (ReadArchiveId)
import FujiAF.Routes (RouteWindow(..))
import qualified FujiAF.UpdateContainer as U
import Numeric (showHex)
import qualified Replacement.FixedImage.Layout as Layout
import qualified Replacement.RootTask.Rtb4GuardReceipt as Guard
import qualified Replacement.RootTask.Rtb4Receipt as Rtb4
import qualified Replacement.RootTask.RtbWire as Wire
import System.FilePath ((</>))
import Text.Read (readMaybe)

newtype Rtb4Build = Rtb4Build Word32
newtype ImageDigest = ImageDigest String deriving (Eq)
data Rtb4Link = Rtb4Link Rtb4Build B.ByteString ImageDigest ImageDigest ImageDigest
newtype UnguardedRtb4Link = UnguardedRtb4Link Rtb4Link
data GuardedRtb4Link = GuardedRtb4Link Rtb4Link ImageDigest
data Rtb4Image = Rtb4Image !Word32 !B.ByteString ![(Wire.Window, B.ByteString)]
newtype ReviewedGuardedImage = ReviewedGuardedImage Rtb4Image

instance FromJSON Rtb4Link where
  parseJSON = withObject "RTB4 staged link" $ \o -> do
    build <- Rtb4Build <$> o .: "build_id"
    encoded <- o .: "challenge_hex"
    challenge <- either fail pure (Wire.decodeChallenge encoded)
    markerPolicy <- o .: "marker_policy"
    unless (markerPolicy == ("retained-stock-void" :: String))
      (fail "RTB4 staged link has a different marker policy")
    Rtb4Link build challenge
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

sha256 :: B.ByteString -> String
sha256 = SHA.sha256Hex . SHA.sha256

readRtb4Image :: Rtb4Link -> Maybe ImageDigest -> FilePath -> FilePath -> IO Rtb4Image
readRtb4Image (Rtb4Link (Rtb4Build build) nonce
  (ImageDigest expectedBoot) (ImageDigest expectedSys) (ImageDigest expectedBody)) guardDigest bootPath sysPath = do
  boot <- H.readRegular 0x2000000 bootPath
  sys <- H.readRegular 4096 sysPath
  unless (sha256 boot == expectedBoot && sha256 sys == expectedSys
    && sha256 (B.take 0x7460 (B.drop 0x00aca420 boot)) == expectedBody)
    (H.failH "RTB4 staged FFBOOT, FFSYS or body differs from its manifest")
  unless (U.word32At boot 0x00aca400 == Layout.recordMagic
    && U.word32At boot 0x00aca404 == Layout.imageBase
    && U.word32At boot 0x00aca408 == 0x7480
    && U.word32At boot 0x00aca410 == build
    && U.word32At boot 0x00aca414 == 0x00ad1880
    && U.word32At boot 0x00aca418 == 0x00ad1880
    && B.take 16 (B.drop 0x00acffe0 boot) == nonce)
    (H.failH "RTB4 staged bank identity or challenge differs")
  forM_ guardDigest $ \(ImageDigest expectedGuard) ->
    unless (sha256 (B.take 0x4400 (B.drop 0x00acb400 boot)) == expectedGuard)
      (H.failH "RTB4 linked guard differs from its manifest")
  identity <- forM Wire.identityWindows $ \w -> do
    let address = Wire.windowAddress w .&. 0x3fffffff
        expected = B.copy (B.take (Wire.windowLength w) (B.drop (fromIntegral address) boot))
    expected `seq` pure (w, expected)
  pure (Rtb4Image build nonce identity)

readUnguardedRtb4Image :: FilePath -> FilePath -> FilePath -> IO Rtb4Image
readUnguardedRtb4Image staged bootPath sysPath = do
  UnguardedRtb4Link link <- readLink staged
  readRtb4Image link Nothing bootPath sysPath

readLink :: FromJSON a => FilePath -> IO a
readLink staged = H.readRegular 65536 staged >>= either H.failH pure . eitherDecodeStrict'

readGuardedRtb4Image :: FilePath -> FilePath -> FilePath -> IO Rtb4Image
readGuardedRtb4Image staged bootPath sysPath = readLink staged >>= \link -> readGuardedImage link bootPath sysPath

readGuardedImage :: GuardedRtb4Link -> FilePath -> FilePath -> IO Rtb4Image
readGuardedImage (GuardedRtb4Link link digest) = readRtb4Image link (Just digest)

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

data ArchiveRead = NormalArchive | FreezeArchive deriving (Eq)

archiveReadName :: ArchiveRead -> String
archiveReadName NormalArchive = "read-ram"
archiveReadName FreezeArchive = "freeze-read-ram"

data ReadRamEvent
  = Prepared !String | StageComplete !String | Identity !String | PassZero
  | RamRead !String | CloseReply | ReadComplete !ArchiveRead !String | Uncertain
  deriving (Eq)

journalEvent :: C.ByteString -> Either String (Maybe ReadRamEvent)
journalEvent line = case readMaybe (C.unpack line) of
  Just (1 :: Int, "camera" :: String, _ :: String, kind :: String, body :: String) -> case kind of
    "prepared" -> pure (Just (Prepared body))
    "stage-complete" | body `elem` ["init", "list", "open", "claim", "release", "close", "exit", "borrow-attachment", "borrow-freeze-attachment"] ->
      pure (Just (StageComplete body))
    "identity" -> pure (Just (Identity body))
    "pass-start"
      | Just clock <- stripPrefix "pass=0;clock-ns=" body
      , Just (_ :: Word64) <- readMaybe clock -> pure (Just PassZero)
      | otherwise -> Left "RTB4 journal has an unexpected pass"
    "ram-read" -> pure (Just (RamRead body))
    "close-reply" -> pure (Just CloseReply)
    "read-ram-complete-stock-unverified" -> pure (Just (ReadComplete NormalArchive body))
    "freeze-read-ram-complete-stock-unverified" -> pure (Just (ReadComplete FreezeArchive body))
    "session-uncertain" -> pure (Just Uncertain)
    _ -> pure Nothing
  _ -> Left "invalid RTB4 journal record"

type ReadWindow = Word32 -> Int -> IO B.ByteString

preparedRead :: ArchiveRead -> ReadRamEvent
preparedRead kind = Prepared (archiveReadName kind ++ ";windows=" ++ count
  ++ ";passes=1;interval-ms=0;read-requests=" ++ count ++ ";writes=none")
  where
    count = show (length guardedWindows)

completedRead :: ArchiveRead -> ReadRamEvent
completedRead kind = ReadComplete kind (show (length guardedWindows) ++ " read requests;passes=1;no write sent")

readJournal :: FilePath -> IO B.ByteString
readJournal directory = H.readRegular (1024 * 1024) (directory </> "journal.v1")

parseJournal :: B.ByteString -> IO [ReadRamEvent]
parseJournal journal = do
  events <- either H.failH pure (traverse journalEvent (C.lines journal))
  pure [event | Just event <- events]

captureRows :: FilePath -> [GuardedWindow] -> IO [((Word32, B.ByteString), ReadRamEvent)]
captureRows directory requested = forM (zip [0 :: Int ..] requested) $ \(index, window) -> do
  let (address, extent) = windowCoordinates window
  bytes <- rtb4Capture (directory </> "ram") address extent
  let row = "pass=0;index=" ++ show index ++ ";address=0x" ++ hexAddress address
         ++ ";length=" ++ show extent ++ ";purpose=" ++ windowPurpose window ++ ";sha256=" ++ sha256 bytes
  pure ((address, bytes), RamRead row)

archivedWindow :: [(Word32, B.ByteString)] -> ReadWindow
archivedWindow captured = readWindow
  where
    windows = M.fromList captured
    readWindow address extent = case M.lookup address windows of
      Just bytes | B.length bytes == extent -> pure bytes
      _ -> H.failH "RTB4 archive window is outside the captured plan"

readNormalArchive :: FilePath -> IO (ReadWindow, B.ByteString)
readNormalArchive directory = do
  journal <- readJournal directory
  unless (C.isSuffixOf "\n" journal) (H.failH "RTB4 journal ends in an incomplete record")
  events <- parseJournal journal
  captures <- captureRows directory guardedWindows
  let expected acquire release = [preparedRead NormalArchive] ++ map StageComplete acquire
        ++ [Identity "X-M1", PassZero] ++ map snd captures ++ [CloseReply]
        ++ map StageComplete release ++ [completedRead NormalArchive]
      discovered = expected ["init", "list", "open", "claim"] ["release", "close", "exit"]
      leased = expected ["borrow-attachment"] []
  unless (events == leased || events == discovered) (H.failH "RTB4 journal differs from the ordered single-pass archive")
  pure (archivedWindow (map fst captures), journal)

checkIdentity :: ReadWindow -> [(Wire.Window, B.ByteString)] -> IO ()
checkIdentity readWindow = mapM_ $ \(w, expected) -> do
  bytes <- readWindow (Wire.windowAddress w) (Wire.windowLength w)
  unless (bytes == expected) (H.failH ("RTB4 identity window differs: " ++ show (Wire.windowRole w)))

decodeRtb4Read :: Rtb4Image -> ReadWindow -> IO (Rtb4.Receipt, Word32)
decodeRtb4Read (Rtb4Image build nonce identity) readWindow = do
  let capture w = readWindow (Wire.windowAddress w) (Wire.windowLength w)
  checkIdentity readWindow identity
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

checkedNormal :: Rtb4Image -> ReadWindow -> IO (Rtb4.Receipt, Guard.Receipt, Word32)
checkedNormal image readWindow = do
  result@(root, receipt, _) <- decodeGuardedRead image readWindow
  unless (Rtb4.normalCleanup root) (H.failH "RTB4 Root receipt differs from normal cleanup")
  unless (Guard.normalBoot receipt) (H.failH "RTB4 guard receipt differs from normal boot")
  pure result

guardedNormalReport :: Rtb4Image -> FilePath -> IO Value
guardedNormalReport image directory = do
  (readWindow, journal) <- readNormalArchive directory
  (root, receipt, tick) <- checkedNormal image readWindow
  pure (guardedReport root receipt tick
    ["scope" .= ("NormalJournalArchive" :: String), "journal_sha256" .= sha256 journal])

data FreezeEnd = FreezeIncomplete | FreezeUncertain | FreezeComplete

freezeEndName :: FreezeEnd -> String
freezeEndName FreezeIncomplete = "incomplete"
freezeEndName FreezeUncertain = "uncertain"
freezeEndName FreezeComplete = "complete"

guardedFreezeReport :: Rtb4Image -> FilePath -> IO Value
guardedFreezeReport image@(Rtb4Image _ _ identity) directory = do
  journal <- readJournal directory
  let (completeRecords, fragment) = C.breakEnd (== '\n') journal
  events <- parseJournal completeRecords
  body <- maybe (H.failH "RTB4 archive was not prepared as a freeze read") pure
    (stripPrefix [preparedRead FreezeArchive] events)
  let start = [StageComplete "borrow-freeze-attachment", Identity "X-M1", PassZero]
      (leading, transfer) = span started body
      (rows, ending) = span ramRead transfer
      count = length rows
      planned = length guardedWindows
      allWindows = count == planned
  unless (leading `isPrefixOf` start && (null rows || leading == start) && count <= planned)
    (H.failH "RTB4 freeze journal has an unexpected acquisition or window count")
  end <- case ending of
    [] -> pure FreezeIncomplete
    [Uncertain] -> pure FreezeUncertain
    [CloseReply] | allWindows -> pure FreezeIncomplete
    [CloseReply, Uncertain] | allWindows -> pure FreezeUncertain
    [CloseReply, complete] | allWindows && complete == completedRead FreezeArchive ->
      pure (if B.null fragment then FreezeComplete else FreezeIncomplete)
    _ -> H.failH "RTB4 freeze journal has an unexpected ending"
  captures <- captureRows directory (take count guardedWindows)
  unless (rows == map snd captures) (H.failH "RTB4 freeze journal differs from the captured window prefix")
  let readWindow = archivedWindow (map fst captures)
  telemetry <- if allWindows
    then do
      (root, guard, tick) <- decodeGuardedRead image readWindow
      pure (Just (guardedReport root guard tick []))
    else do
      checkIdentity readWindow (take count identity)
      pure Nothing
  pure (object
    [ "scope" .= ("FreezeDiagnosticArchive" :: String)
    , "journal_sha256" .= sha256 journal
    , "journal_state" .= freezeEndName end
    , "windows_captured" .= count
    , "windows_planned" .= planned
    , "telemetry" .= telemetry
    ])
  where
    started StageComplete{} = True
    started Identity{} = True
    started PassZero = True
    started _ = False
    ramRead RamRead{} = True
    ramRead _ = False

newtype AcceptedGuardedArchive = AcceptedGuardedArchive { guardedArchiveIdentity :: ReadArchiveId }

prepareReviewedGuardedImage :: FilePath -> FilePath -> FilePath -> IO ReviewedGuardedImage
prepareReviewedGuardedImage staged bootPath sysPath = do
  link@(GuardedRtb4Link (Rtb4Link _ _ boot sys _) _) <- readLink staged
  unless (boot == ImageDigest "538be635f245919c5f4db6e315124f69a07d8765027fcc544d06bee89ab6f4e0"
    && sys == ImageDigest "c393cd3cabdedb7680a92855539d4a9bc9b7ec18dcb09b9b73ec4e6ad5c6c19e")
    (H.failH "RTB4 archive requires the reviewed guarded image")
  ReviewedGuardedImage <$> readGuardedImage link bootPath sysPath

acceptedGuardedArchive :: ReviewedGuardedImage -> FilePath -> IO AcceptedGuardedArchive
acceptedGuardedArchive (ReviewedGuardedImage image) directory = do
  LeasedRamCapture identity payloads <- verifyLeasedXm1Capture (zipWith route [0..] guardedWindows) directory
    `catch` \(BrokerFailure detail) -> H.failH detail
  _ <- checkedNormal image (archivedWindow (zip (map (fst . windowCoordinates) guardedWindows) payloads))
  pure (AcceptedGuardedArchive identity)
  where
    route index window = let (address, extent) = windowCoordinates window
      in RouteWindow index (fromIntegral address) extent (windowPurpose window)
