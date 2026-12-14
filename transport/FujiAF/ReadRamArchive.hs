module FujiAF.ReadRamArchive
  ( RamPayloads(..), readRamPayloads, verifiedRamPayloads, recordRamRehearsal
  , checkBodyBStockPair, readPinnedRamWatch ) where

import Control.Monad (forM, forM_, unless)
import Control.Monad.Trans.Class (lift)
import Control.Monad.Trans.State.Strict (StateT, evalStateT, get, put)
import Data.Bits ((.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (digitToInt)
import Data.List (sort, sortOn, stripPrefix)
import Data.Word (Word8, Word64)
import qualified FujiAF.Broker as P
import FujiAF.JSON (decodeStrictIntegers)
import FujiAF.PlanDocument (parseRoutePlan, privateRegular)
import FujiAF.Probe (gateIndex, probeName)
import FujiAF.Read
import FujiAF.ReadRam
import FujiAF.Routes
import FujiAF.StoredGate (openReplyTail)
import FujiAF.SHA256 (sha256)
import FujiAF.Transport (recordWithin)
import System.Directory (listDirectory)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Files (fileMode, fileOwner, getSymbolicLinkStatus, isDirectory)
import System.Posix.User (getEffectiveUserID)
import Text.Read (readMaybe)

data RamPayloads = RamPayloads
  { configPayload :: B.ByteString
  , ramPayloads :: [B.ByteString]
  } deriving (Eq)

data Kind = Prepared | Intent | Complete | Outcome | Reply | Identity | Config | Gate | Pass
  | RamRead | CloseReply | Finished | Outgoing | Rehearsal deriving (Eq, Show)

data Event = Event Word64 Kind String

data ArchiveOrigin = ScriptedReplies | UnattestedTransport deriving (Eq, Show)

data Archive = Archive
  { payloads :: RamPayloads
  , origin :: ArchiveOrigin
  , started :: Word64
  , finished :: Word64
  , journalHash :: String
  , outgoingHash :: String
  }

type Transcript = StateT [Event] (Either String)

require :: Bool -> String -> Either String ()
require ok message = unless ok (Left message)

checked :: Either String a -> IO a
checked = either P.reject pure

readPinnedRamWatch :: String -> FilePath -> IO RamWatch
readPinnedRamWatch digest path = do
  bytes <- privateRegular "pinned RAM plan" path routePlanDocumentCap
  checked (require (sha256 bytes == digest) "RAM plan digest differs from the pinned plan")
  value <- checked (decodeStrictIntegers bytes)
  windows <- parseRoutePlan value
  checked (mkRamWatch windows singlePass)

privateDirectory :: FilePath -> IO ()
privateDirectory path = do
  status <- getSymbolicLinkStatus path
  uid <- getEffectiveUserID
  checked (require (isDirectory status && fileOwner status == uid && fileMode status .&. 0o077 == 0)
    "private owned nonsymlink archive directory required")

readRamPayloads :: RamWatch -> FilePath -> IO RamPayloads
readRamPayloads watch directory = do
  checked (require (isAbsolute directory && watchOperation watch == ReadRamOperation && pacingPasses (watchPacing watch) == 1)
    "archive requires an absolute path and a single RAM read pass")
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

rehearsalEvent, rehearsalDescription :: String
rehearsalEvent = "offline-rehearsal"
rehearsalDescription = "scripted replies; no camera provider"

recordRamRehearsal :: RamWatch -> FilePath -> IO ()
recordRamRehearsal watch directory =
  recordWithin (readRamJournalCapBytes watch) directory rehearsalEvent rehearsalDescription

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
      label | label == rehearsalEvent -> Right Rehearsal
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

transfer :: P.Transfer -> Transcript [Word8]
transfer packet = do
  let label = "dispatch " ++ show packet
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

transcript :: [RouteWindow] -> RamPayloads -> Transcript ()
transcript windows capture = do
  let count = show (length windows)
      control code size sid = transfer (P.controlTransfer (P.control code size sid))
      input size = transfer (P.BulkIn 0x81 size)
      exchange sid frame size = do
        _ <- control 0xd0 (length frame) sid
        _ <- transfer (P.BulkOut 2 frame)
        _ <- control 0xd1 size sid
        input size
  exactEvent Prepared ("read-ram;windows=" ++ count ++ ";passes=1;interval-ms=0;read-requests=" ++ count ++ ";writes=none")
  mapM_ stage ["init","list","open","claim"]
  _ <- control 0xc0 8 0
  opened <- input 8
  sid <- lift $ case opened of
    lo:hi:tailBytes | tailBytes == openReplyTail -> Right (fromIntegral lo + 256 * fromIntegral hi)
    _ -> Left "native camera session lacks the C0 constant tail"
  productReply <- exchange sid P.identityPacket 128
  productId <- lift (P.decodeProduct productReply)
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
  forM_ (zip windows (ramPayloads capture)) $ \(window, file) -> do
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
  mapM_ stage ["release","close","exit"]
  exactEvent Finished (count ++ " read requests;passes=1;no write sent")
  extra <- get
  lift (require (null extra) "extra native camera transcript events after completion")

verifyArchive :: RamWatch -> FilePath -> IO Archive
verifyArchive watch directory = do
  capture <- readRamPayloads watch directory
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
          Event _ Rehearsal body : rest | body == rehearsalDescription -> (ScriptedReplies, rest)
          _ -> (UnattestedTransport, events)
    evalStateT (transcript (watchWindows watch) capture) session
    case events of
      first:_ -> pure (Archive capture source (recordTick first) (recordTick (last events)) (sha256 journal) (sha256 outgoing))
      [] -> Left "empty native camera archive"

verifiedRamPayloads :: RamWatch -> FilePath -> IO RamPayloads
verifiedRamPayloads watch directory = payloads <$> verifyArchive watch directory

checkBodyBStockPair :: FilePath -> FilePath -> FilePath -> FilePath -> IO ()
checkBodyBStockPair plan manifest prePath postPath = do
  watch <- readPinnedRamWatch "7bf6881bc9f556ca528ee3a3dffe9c1a090cd8e6118bd839b325385b32932d53" plan
  expected <- privateRegular "pinned Body B stock window manifest" manifest 4096
  checked (require (sha256 expected == "2678bf3867bb84dd926a987d9c18293f6b15231ac0b77a4a0cbac74f13cd0ceb")
    "ordinary-stock RAM manifest digest differs from the pinned sources")
  pre <- verifyArchive watch prePath
  post <- verifyArchive watch postPath
  checked (require (origin pre == origin post) "stock archives mix scripted replies with unattested transport provenance")
  checked (require (finished pre < started post) "stock archives are not distinct, ordered sessions on one host clock")
  let stockConfig = "c16c5e7ad8b1fadd7109c5f2e1190c68226fcd29472d0169a9d678247f558872"
      expectedRows = lines (C.unpack expected)
      rows archive = zipWith entry (watchWindows watch) (ramPayloads (payloads archive))
      entry w bytes = show (routeWindowIndex w) ++ "\t0x" ++ probeName (routeWindowAddress w)
        ++ "\t" ++ show (B.length bytes) ++ "\t" ++ sha256 bytes
  checked (require (length expectedRows == length (watchWindows watch)) "pinned stock manifest window count differs")
  forM_ [("pre", pre), ("post", post)] $ \(side, archive) -> do
    checked (require (sha256 (configPayload (payloads archive)) == stockConfig) (side ++ " Body B config window 0 differs from ordinary stock"))
    forM_ (zip3 (watchWindows watch) expectedRows (rows archive)) $ \(w, wanted, observed) ->
      checked (require (observed == wanted) (side ++ " stock RAM window differs at 0x" ++ probeName (routeWindowAddress w)))
  checked (require (payloads pre == payloads post) "pre/post Body B stock bytes differ")
  forM_ [("pre", pre), ("post", post)] $ \(side, archive) ->
    putStrLn (side ++ " origin=" ++ show (origin archive) ++ " host-monotonic-ns=" ++ show (started archive) ++ ".." ++ show (finished archive)
      ++ " journal-sha256=" ++ journalHash archive ++ " outgoing-sha256=" ++ outgoingHash archive)
  putStrLn ("config-000000\t256\t" ++ stockConfig)
  mapM_ putStrLn (rows pre)
  putStrLn "PASS: 19 RAM windows and config window 0 match between archives and pinned ordinary-stock sources; physical session provenance unverified"
