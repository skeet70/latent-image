{-# LANGUAGE OverloadedStrings #-}
module FujiAF.BodyBStockArchive
  ( AcceptedStockPre, PrecheckDigest, acceptedPrecheckDigest, acceptedPrecheckArchive, precheckDigest
  , AcceptedStockRestoration, acceptedRestorationBinding, acceptStockRestoration
  , acceptStockCapture, acceptedStockPre, checkPre, checkPair, stockEndpointPairSupported
  , StockPlan, StockReference, loadStockPlan, stockPlanWatch, loadStockReference, stockReferencePlan
  , LeasedRamCapture(..), verifyLeasedXm1Capture
  ) where

import Control.Monad (forM, forM_, unless)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.State.Strict (StateT, evalStateT, get, put)
import Data.Aeson (Value, encode, object, (.=))
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Char (digitToInt)
import Data.List (sort, sortOn, stripPrefix)
import Data.Word (Word8, Word64)
import qualified FujiAF.Broker as P
import FujiAF.PlanDocument (privateRegular, readRoutePlanFileWithBytes)
import FujiAF.Probe (gateIndex, probeName)
import FujiAF.Read (decodeReadReply, readReplyBytes, readRequestFrame, readWindowLength)
import FujiAF.ReadRam
  ( JournalDigest(..), OutgoingDigest(..), RamWatch, ReadArchiveId(..), gateWindow, mkRamWatch, ramCaptureName
  , readArchiveIdentity, readRamJournalCapBytes, singlePass, watchWindows )
import FujiAF.Routes (RouteWindow(..), decodeRouteReply, routeReplyBytes, routeRequestFrame)
import FujiAF.SHA256 (sha256)
import FujiAF.StoredGate (openReplyTail)
import FujiAF.Transport (hexDigest)
import System.Directory (listDirectory)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Files (fileMode, fileOwner, getSymbolicLinkStatus, isDirectory)
import System.Posix.User (getEffectiveUserID)
import Text.Read (readMaybe)

data RamPayloads = RamPayloads
  { configPayload :: B.ByteString
  , windowPayloads :: [B.ByteString]
  }

data Kind = Prepared | Intent | Complete | Outcome | Reply | Identity | Config | Gate | Pass
  | RamRead | CloseReply | Finished | Outgoing | Rehearsal deriving (Eq, Show)

data Event = Event Word64 Kind String
newtype PrecheckDigest = PrecheckDigest String deriving (Eq, Show)
data AcceptedStockPre = AcceptedStockPre !PrecheckDigest !Archive ![StockReading]
data AcceptedStockRestoration = AcceptedStockRestoration !PrecheckDigest !ReadArchiveId

precheckDigest :: String -> Either String PrecheckDigest
precheckDigest digest
  | hexDigest digest = Right (PrecheckDigest digest)
  | otherwise = Left "expected a lowercase precheck SHA-256"

acceptedPrecheckDigest :: AcceptedStockPre -> PrecheckDigest
acceptedPrecheckDigest (AcceptedStockPre digest _ _) = digest

acceptedPrecheckArchive :: AcceptedStockPre -> ReadArchiveId
acceptedPrecheckArchive (AcceptedStockPre _ archive _) = capturedArchiveId archive

acceptedRestorationBinding :: AcceptedStockRestoration -> (PrecheckDigest, ReadArchiveId)
acceptedRestorationBinding (AcceptedStockRestoration pre archive) = (pre, archive)

data BulkRoute = ModelBulk | StockHighSpeedBulk

bulkEndpoints :: BulkRoute -> (Int, Int)
bulkEndpoints ModelBulk = (0x81, 0x02)
bulkEndpoints StockHighSpeedBulk = (0x82, 0x01)

stockBulkRoutes :: [BulkRoute]
stockBulkRoutes = [ModelBulk, StockHighSpeedBulk]

stockEndpointPairSupported :: (Int, Int) -> Bool
stockEndpointPairSupported pair = any ((== pair) . bulkEndpoints) stockBulkRoutes

data ArchiveOrigin = ScriptedReplies | UnattestedTransport deriving (Eq)
data Acquisition = AnyNativeRead | LeasedXm1Read deriving (Eq)
data LeasedRamCapture = LeasedRamCapture !ReadArchiveId ![B.ByteString]

data Archive = Archive
  { payloads :: RamPayloads
  , origin :: ArchiveOrigin
  , started :: Word64
  , finished :: Word64
  , capturedArchiveId :: ReadArchiveId
  }

type Transcript = StateT [Event] (Either String)

require :: Bool -> String -> Either String ()
require ok message = unless ok (Left message)

checked :: Either String a -> IO a
checked = either P.reject pure

privateDirectory :: FilePath -> IO ()
privateDirectory path = do
  status <- getSymbolicLinkStatus path
  uid <- getEffectiveUserID
  checked (require (isDirectory status && fileOwner status == uid && fileMode status .&. 0o077 == 0)
    "private owned nonsymlink archive directory required")

readPayloads :: RamWatch -> FilePath -> IO RamPayloads
readPayloads watch directory = do
  checked (require (isAbsolute directory) "archive requires an absolute path")
  let ram = directory </> "ram"
      files = [(ramCaptureName 0 (routeWindowAddress w) ++ ".bin", routeWindowBytes w) | w <- watchWindows watch]
      exact path size = do
        bytes <- privateRegular "RAM archive capture" path size
        checked (require (B.length bytes == size) ("RAM archive capture length differs: " ++ path))
        pure bytes
  privateDirectory directory
  privateDirectory ram
  names <- sort <$> listDirectory ram
  checked (require (names == sort (map fst files)) "RAM archive has missing or extra window files")
  config <- exact (directory </> "config-000000.bin") readWindowLength
  windows <- forM files (\(name,size) -> exact (ram </> name) size)
  pure (RamPayloads config windows)

recordTick :: Event -> Word64
recordTick (Event tick _ _) = tick

positiveTick :: String -> Either String Word64
positiveTick text = case readMaybe text of
  Just tick | tick > 0 && show tick == text -> Right tick
  _ -> Left "invalid archive clock"

parseEvent :: C.ByteString -> Either String Event
parseEvent line = case readMaybe (C.unpack line) :: Maybe (Int,String,String,String,String) of
  Just row@(1,"camera",time,event,body) | C.pack (show row) == line -> do
    tick <- positiveTick time
    kind <- case event of
      "prepared" -> Right Prepared
      "stage-intent" -> Right Intent
      "stage-complete" -> Right Complete
      "native-outcome" -> Right Outcome
      "reply-before-deadline-check" -> Right Reply
      "identity" -> Right Identity
      "window-complete" -> Right Config
      "gate" -> Right Gate
      "pass-start" -> Right Pass
      "ram-read" -> Right RamRead
      "close-reply" -> Right CloseReply
      "read-ram-complete-stock-unverified" -> Right Finished
      "outgoing-before-dispatch" -> Right Outgoing
      "offline-rehearsal" -> Right Rehearsal
      _ -> Left ("unexpected or uncertain archive event: " ++ event)
    pure (Event tick kind body)
  _ -> Left "invalid native camera journal line"

readLog :: Bool -> C.ByteString -> Either String [Event]
readLog outgoing bytes = do
  require (not (B.null bytes) && B.last bytes == 10) "missing or unterminated native camera journal"
  events <- traverse parseEvent (C.lines bytes)
  require (all (\(Event _ kind _) -> (kind == Outgoing) == outgoing) events) "archive event is in the wrong journal"
  require (ordered events) "native camera journal timestamps repeat or run backwards"
  pure events

ordered :: [Event] -> Bool
ordered events = and (zipWith (<) ticks (drop 1 ticks))
  where ticks = map recordTick events

consume :: Kind -> Transcript String
consume kind = do
  remaining <- get
  case remaining of
    Event _ actual body : rest | kind == actual -> put rest >> pure body
    _ -> lift (Left ("native camera transcript expected " ++ show kind))

exactEvent :: Kind -> String -> Transcript ()
exactEvent kind wanted = do
  actual <- consume kind
  lift (require (actual == wanted) ("native camera transcript differs at " ++ show kind ++ ": expected " ++ wanted))

stage :: String -> Transcript ()
stage name = exactEvent Intent name >> exactEvent Complete name

replyBytes :: String -> Either String [Word8]
replyBytes [] = Right []
replyBytes (a:b:rest) | all (`elem` ("0123456789abcdef" :: String)) [a,b] =
  (fromIntegral (digitToInt a * 16 + digitToInt b) :) <$> replyBytes rest
replyBytes _ = Left "native camera reply contains invalid hex"

dispatchLabel :: P.Transfer -> String
dispatchLabel packet = "dispatch " ++ show packet

openBulkRoute :: Transcript BulkRoute
openBulkRoute = do
  events <- get
  lift $ case events of
    Event _ Intent label : _ ->
      case filter (\route -> label == dispatchLabel (P.BulkIn (fst (bulkEndpoints route)) 8)) stockBulkRoutes of
        [route] -> Right route
        _ -> Left "unsupported native RAM archive bulk input at session open"
    _ -> Left "native camera transcript expected Intent"

transfer :: P.Transfer -> Transcript [Word8]
transfer packet = do
  let label = dispatchLabel packet
      outgoing bytes = exactEvent Outgoing (show packet ++ ";bytes=" ++ P.hexBytes bytes) >> pure (length bytes, 0)
  (count, responseLength) <- case packet of
    P.ControlWrite _ _ _ _ bytes -> outgoing bytes
    P.BulkOut _ bytes -> outgoing bytes
    P.BulkIn _ size -> pure (size, size)
  exactEvent Intent label
  raw <- consume Outcome
  bytes <- lift $ case readMaybe raw :: Maybe (Int,Int,String) of
    Just outcome@(0,n,encoded) | n == count && raw == show outcome && length encoded == 2 * responseLength -> replyBytes encoded
    _ -> Left ("native camera transfer was short, lost or unsuccessful: " ++ label)
  exactEvent Reply (show (count, P.hexBytes bytes))
  exactEvent Complete label
  pure bytes

transcript :: Acquisition -> [RouteWindow] -> RamPayloads -> Transcript ()
transcript acquisition windows capture = do
  let count = show (length windows)
      control code size sid = transfer (P.controlTransfer (P.control code size sid))
  exactEvent Prepared ("read-ram;windows=" ++ count ++ ";passes=1;interval-ms=0;read-requests=" ++ count ++ ";writes=none")
  records <- get
  let leased = case records of
        Event _ Intent "borrow-attachment" : _ -> True
        _ -> False
  lift (require (acquisition /= LeasedXm1Read || leased) "native RAM archive did not borrow its attachment")
  mapM_ stage (if leased then ["borrow-attachment"] else ["init","list","open","claim"])
  _ <- control 0xc0 8 0
  (inEndpoint, outEndpoint) <- bulkEndpoints <$> openBulkRoute
  let input size = transfer (P.BulkIn inEndpoint size)
      exchange sid frame size = do
        _ <- control 0xd0 (length frame) sid
        _ <- transfer (P.BulkOut outEndpoint frame)
        _ <- control 0xd1 size sid
        input size
  opened <- input 8
  sid <- lift $ case opened of
    lo:hi:tailBytes | tailBytes == openReplyTail -> Right (fromIntegral lo + 256 * fromIntegral hi)
    _ -> Left "native camera session lacks the C0 constant tail"
  productReply <- exchange sid P.identityPacket 128
  productId <- lift (P.decodeProduct productReply)
  lift (require (acquisition /= LeasedXm1Read || productId == "X-M1") "leased RAM archive identity differs from X-M1")
  exactEvent Identity productId
  configReply <- exchange sid (readRequestFrame gateWindow) readReplyBytes
  config <- lift (B.pack <$> decodeReadReply gateWindow configReply)
  lift (require (config == configPayload capture) "config file differs from native camera reply")
  exactEvent Config ("config-000000;sha256=" ++ sha256 config)
  let gate = B.index config gateIndex
  lift (require (gate /= 0) "native camera RAM read requires nonzero stored 0xf7")
  exactEvent Gate ("f7=0x" ++ P.hexBytes [gate])
  pass <- consume Pass
  _ <- lift (maybe (Left "native camera transcript must have exactly pass 0") positiveTick (stripPrefix "pass=0;clock-ns=" pass))
  forM_ (zip windows (windowPayloads capture)) $ \(window, file) -> do
    let address = routeWindowAddress window
        size = routeWindowBytes window
        location = "0x" ++ probeName address
    reply <- exchange sid (routeRequestFrame address size) (routeReplyBytes size)
    bytes <- lift (B.pack <$> decodeRouteReply address size reply)
    lift (require (bytes == file) ("RAM archive file differs from its native camera reply at " ++ location))
    exactEvent RamRead ("pass=0;index=" ++ show (routeWindowIndex window) ++ ";address=" ++ location
      ++ ";length=" ++ show size ++ ";purpose=" ++ routeWindowPurpose window ++ ";sha256=" ++ sha256 bytes)
  _ <- control 0xc4 2 sid
  _ <- input 2
  exactEvent CloseReply "opaque bytes; stock restoration unobserved"
  unless leased (mapM_ stage ["release","close","exit"])
  exactEvent Finished (count ++ " read requests;passes=1;no write sent")
  extra <- get
  lift (require (null extra) "extra native camera transcript events after completion")

verifyArchive :: Acquisition -> RamWatch -> FilePath -> IO Archive
verifyArchive acquisition watch directory = do
  capture <- readPayloads watch directory
  names <- sort <$> listDirectory directory
  checked (require (names == ["config-000000.bin","journal.v1","outgoing.v1","ram"]) "native RAM archive has missing or extra top-level files")
  let cap = readRamJournalCapBytes watch
  journal <- privateRegular "RAM archive journal" (directory </> "journal.v1") cap
  outgoing <- privateRegular "RAM archive outgoing journal" (directory </> "outgoing.v1") cap
  checked $ do
    records <- readLog False journal
    sent <- readLog True outgoing
    let events = sortOn recordTick (records ++ sent)
    require (ordered events) "native camera journal and outgoing timestamps overlap"
    let (source, session) = case events of
          Event _ Rehearsal "scripted replies; no camera provider" : rest -> (ScriptedReplies, rest)
          _ -> (UnattestedTransport, events)
    require (acquisition /= LeasedXm1Read || source == UnattestedTransport) "scripted replies cannot prove a leased RAM capture"
    evalStateT (transcript acquisition (watchWindows watch) capture) session
    case events of
      first:_ -> pure (Archive capture source (recordTick first) (recordTick (last events)) (readArchiveIdentity journal outgoing))
      [] -> Left "empty native camera archive"

verifyLeasedXm1Capture :: [RouteWindow] -> FilePath -> IO LeasedRamCapture
verifyLeasedXm1Capture windows directory = do
  watch <- checked (mkRamWatch windows singlePass)
  archive <- verifyArchive LeasedXm1Read watch directory
  pure (LeasedRamCapture (capturedArchiveId archive) (windowPayloads (payloads archive)))

archiveBinding :: Archive -> Value
archiveBinding archive = object
  [ "origin" .= (case origin archive of ScriptedReplies -> "scripted_replies"; UnattestedTransport -> "unattested_transport" :: String)
  , "physical_session_attested" .= False
  , "start_host_monotonic_ns" .= started archive
  , "finish_host_monotonic_ns" .= finished archive
  , "journal_sha256" .= journal
  , "outgoing_sha256" .= outgoing
  ]
  where ReadArchiveId (JournalDigest journal) (OutgoingDigest outgoing) = capturedArchiveId archive

newtype StockPlan = StockPlan { stockPlanWatch :: RamWatch }
data StockReference = StockReference !StockPlan ![String]

stockReferencePlan :: StockReference -> StockPlan
stockReferencePlan (StockReference plan _) = plan

newtype ByteOffset = ByteOffset Int
data StockProjection = WholeWindow | SelectedWords [ByteOffset]
data StockReading = StockReading RouteWindow Int StockProjection String

stockPlanHash, stockManifestHash, stockConfigHash :: String
stockPlanHash = "920ca56df8c7467554f7a4ea63eac2139412f622d3083095fa68f3d5b562da07"
stockManifestHash = "570a2b02fae0d2f1b7a4a4f8b64c6c63221c21ffb7c144b91063cff7a17f6716"
stockConfigHash = "c16c5e7ad8b1fadd7109c5f2e1190c68226fcd29472d0169a9d678247f558872"

-- The last two windows contain volatile task records; only the pinned word offsets must match.
stockProjection :: RouteWindow -> StockProjection
stockProjection window = case routeWindowIndex window of
  18 -> SelectedWords (map ByteOffset [0x10, 0x14, 0x20, 0x24])
  19 -> SelectedWords (map ByteOffset [0x08, 0x20])
  _ -> WholeWindow

projectWindow :: StockProjection -> B.ByteString -> B.ByteString
projectWindow WholeWindow bytes = bytes
projectWindow (SelectedWords offsets) bytes =
  B.concat [B.take 4 (B.drop offset bytes) | ByteOffset offset <- offsets]

loadStockPlan :: FilePath -> IO StockPlan
loadStockPlan plan = do
  (bytes, windows) <- readRoutePlanFileWithBytes plan
  checked (require (sha256 bytes == stockPlanHash) "RAM plan digest differs from the pinned plan")
  StockPlan <$> checked (mkRamWatch windows singlePass)

loadStockReference :: FilePath -> FilePath -> IO StockReference
loadStockReference plan manifest = do
  stock <- loadStockPlan plan
  expected <- privateRegular "pinned Body B stock window manifest" manifest 4096
  checked (require (sha256 expected == stockManifestHash) "ordinary-stock RAM manifest digest differs from the pinned sources")
  let rows = lines (C.unpack expected)
  checked (require (length rows == length (watchWindows (stockPlanWatch stock))) "pinned stock manifest window count differs")
  pure (StockReference stock rows)

checkedStock :: StockReference -> FilePath -> IO (Archive, [StockReading])
checkedStock (StockReference (StockPlan watch) expected) path = do
  archive <- verifyArchive AnyNativeRead watch path
  let captured = payloads archive
  checked (require (sha256 (configPayload captured) == stockConfigHash) "Body B config window 0 differs from ordinary stock")
  readings <- forM (zip3 (watchWindows watch) expected (windowPayloads captured)) $ \(w,wanted,bytes) -> do
    let size = B.length bytes
        projection = stockProjection w
        digest = sha256 (projectWindow projection bytes)
        address = "0x" ++ probeName (routeWindowAddress w)
        row = show (routeWindowIndex w) ++ "\t" ++ address ++ "\t" ++ show size ++ "\t" ++ digest
    checked (require (row == wanted) ("stock RAM window differs at " ++ address))
    pure (StockReading w size projection digest)
  pure (archive, readings)

stockFindings :: [StockReading] -> Value
stockFindings readings = object
  [ "plan_sha256" .= stockPlanHash
  , "stock_manifest_sha256" .= stockManifestHash
  , "config_window0" .= object ["length" .= readWindowLength, "sha256" .= stockConfigHash]
  , "ram_windows" .= map reading readings
  ]
  where
    reading (StockReading window size projection digest) =
      object (["index" .= routeWindowIndex window
        , "address" .= ("0x" ++ probeName (routeWindowAddress window))
        , "length" .= size
        ] ++ case projection of
          WholeWindow -> ["sha256" .= digest]
          SelectedWords offsets ->
            [ "word_offsets" .= [offset | ByteOffset offset <- offsets]
            , "selected_sha256" .= digest
            ])

precheckReceipt :: Archive -> [StockReading] -> BL.ByteString
precheckReceipt archive readings = encode (object
  [ "schema" .= (1 :: Int), "scope" .= ("body-b-ordinary-stock-precheck" :: String)
  , "archive" .= archiveBinding archive, "stock" .= stockFindings readings
  ]) <> "\n"

checkPre :: FilePath -> FilePath -> FilePath -> IO ()
checkPre plan manifest path = do
  reference <- loadStockReference plan manifest
  (archive, readings) <- checkedStock reference path
  BL.putStr (precheckReceipt archive readings)

acceptStockCapture :: StockReference -> FilePath -> IO AcceptedStockPre
acceptStockCapture reference path = do
  (archive, readings) <- checkedStock reference path
  let digest = PrecheckDigest (sha256 (BL.toStrict (precheckReceipt archive readings)))
  pure (AcceptedStockPre digest archive readings)

acceptedStockPre :: FilePath -> FilePath -> FilePath -> PrecheckDigest -> FilePath -> IO AcceptedStockPre
acceptedStockPre plan manifest receipt digest path =
  loadStockReference plan manifest >>= \reference -> loadAccepted reference receipt digest path

loadAccepted :: StockReference -> FilePath -> PrecheckDigest -> FilePath -> IO AcceptedStockPre
loadAccepted reference receiptPath digest@(PrecheckDigest acceptedHash) prePath = do
  accepted <- privateRegular "accepted Body B stock precheck receipt" receiptPath 16384
  checked (require (sha256 accepted == acceptedHash) "stock precheck receipt digest differs from the accepted digest")
  (pre, readings) <- checkedStock reference prePath
  checked (require (accepted == BL.toStrict (precheckReceipt pre readings)) "pre archive differs from the accepted stock precheck receipt")
  pure (AcceptedStockPre digest pre readings)

checkedRestoration :: StockReference -> AcceptedStockPre -> FilePath -> IO Archive
checkedRestoration reference (AcceptedStockPre _ pre readings) postPath = do
  (post, _) <- checkedStock reference postPath
  checked (require (origin pre == origin post) "stock archives mix scripted replies with unattested transport provenance")
  checked (require (finished pre < started post) "stock archive timestamps are not distinct and ordered")
  let projected archive = let captured = payloads archive in
        (configPayload captured, zipWith (\(StockReading _ _ projection _) -> projectWindow projection)
          readings (windowPayloads captured))
  checked (require (projected pre == projected post) "pre/post Body B stock bytes differ")
  pure post

acceptStockRestoration :: StockReference -> AcceptedStockPre -> FilePath -> IO AcceptedStockRestoration
acceptStockRestoration reference pre postPath = do
  post <- checkedRestoration reference pre postPath
  pure (AcceptedStockRestoration (acceptedPrecheckDigest pre) (capturedArchiveId post))

checkPair :: FilePath -> FilePath -> FilePath -> PrecheckDigest -> FilePath -> FilePath -> IO ()
checkPair plan manifest receiptPath digest prePath postPath = do
  reference <- loadStockReference plan manifest
  accepted@(AcceptedStockPre (PrecheckDigest acceptedHash) pre readings) <- loadAccepted reference receiptPath digest prePath
  post <- checkedRestoration reference accepted postPath
  BL.putStr (encode (object
    [ "schema" .= (1 :: Int), "scope" .= ("body-b-stock-restoration-byte-match" :: String)
    , "precheck_receipt_sha256" .= acceptedHash
    , "pre" .= archiveBinding pre, "post" .= archiveBinding post, "stock" .= stockFindings readings
    ]) <> "\n")

