-- read-ram's session over one to four short windows, read round after round
-- without a pause until the time is up or a read fails: for words that change
-- while the camera switches off, where the failed read is the expected end.
-- Only a failure that the USB provider reports, after a complete round, is
-- that end.
--
-- One round's outgoing frames are durable before the first round; every round
-- sends the same ones. A round leaves one line in rounds.v1, appended without
-- a sync. The file is synced once, when the loop ends.
module FujiAF.WatchRam
  ( WordWatch, mkWordWatch, wordWindows, wordSeconds
  , watchRamMaxWindows, watchRamMaxLength, watchRamMaxSeconds
  , watchRamArguments, WatchEnd (..), WatchResult (..), watchRamResultLine
  , roundsFile, runWatchRam
  ) where

import Control.Exception
import Control.Monad (forM_, unless, when)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (isDigit)
import Data.IORef
import Data.List (isPrefixOf)
import Data.Maybe (isNothing)
import Data.Word (Word64)
import System.FilePath ((</>))
import FujiAF.Transport
import FujiAF.Read
  ( decodeReadReply, journalCapFor, readReplyBytes, readRequestBytes, readRequestFrame, sessionFixedTransfers )
import FujiAF.Probe (debugRequestBytes, gateIndex, probeName, transfersPerRequest)
import FujiAF.ReadRam (gateWindow, mkRamWatch, singlePass, watchWindows)
import FujiAF.Routes (RouteWindow(..), decodeRouteReply, routeReplyBytes, routeRequestFrame)
import FujiAF.StoredGate (openReplyTail)
import FujiAF.SHA256 (sha256)
import qualified FujiAF.Broker as P

data WordWatch = WordWatch { wordWindows :: [RouteWindow], wordSeconds :: Int }
  deriving (Eq, Show)

watchRamMaxWindows, watchRamMaxLength, watchRamMaxSeconds :: Int
watchRamMaxWindows = 4
watchRamMaxLength = 16
watchRamMaxSeconds = 120

mkWordWatch :: [RouteWindow] -> Int -> Either String WordWatch
mkWordWatch windows seconds = do
  checked <- watchWindows <$> mkRamWatch windows singlePass
  unless (length checked <= watchRamMaxWindows)
    (Left ("watch-ram reads at most "++show watchRamMaxWindows++" windows, not "++show (length checked)))
  unless (all ((<= watchRamMaxLength) . routeWindowBytes) checked)
    (Left ("watch-ram window length must be 1.."++show watchRamMaxLength++" bytes"))
  unless (seconds >= 1 && seconds <= watchRamMaxSeconds)
    (Left ("--seconds must be 1.."++show watchRamMaxSeconds++", not "++show seconds))
  pure (WordWatch checked seconds)

-- PLAN_JSON --seconds N, then at most one OUTDIR.
watchRamArguments :: [String] -> Maybe (FilePath, Int, Maybe FilePath)
watchRamArguments tokens = case tokens of
  plan:"--seconds":seconds:rest
    | not (flag plan), not (null seconds), length seconds <= 6, all isDigit seconds -> (,,) plan (read seconds) <$> outdir rest
  _ -> Nothing
  where
    flag = isPrefixOf "-"
    outdir [] = Just Nothing
    outdir [directory] | not (flag directory) = Just (Just directory)
    outdir _ = Nothing

-- CallOutstanding is a transfer that never came back. No provider call follows it.
data WatchEnd = TimeUp | ReadFailed String | CallOutstanding String
  deriving (Eq, Show)

-- watchCleanup holds the cleanup stages that failed. After a failed read the
-- camera may be gone, so they do not fail the session then.
data WatchResult = WatchResult { watchRounds :: Int, watchEnd :: WatchEnd, watchCleanup :: [String] }
  deriving (Eq, Show)

watchRamResultLine :: WatchResult -> String
watchRamResultLine result = "watch-ram: "++show (watchRounds result)++" complete rounds;end="
  ++(case watchEnd result of
       TimeUp -> "time up"
       ReadFailed reason -> "read failed: "++reason
       CallOutstanding reason -> "call outstanding, cut the supply: "++reason)
  ++(if null (watchCleanup result) then "" else ";cleanup failed: "++show (watchCleanup result))
  ++";no write sent"

roundsFile :: FilePath
roundsFile = "rounds.v1"

watchRamJournalCapBytes :: Int
watchRamJournalCapBytes = journalCapFor watchRamMaxWindows

-- The session's fixed transfers, one round, and the watched time.
watchRamDeadlineMs :: WordWatch -> Int
watchRamDeadlineMs watch =
  transferTimeoutMs*(sessionFixedTransfers + transfersPerRequest*(2 + length (wordWindows watch))) + 1000*wordSeconds watch

-- The action runs once, after the first complete round.
runWatchRam :: WordWatch -> IO () -> Clock -> UsbApi -> FilePath -> IO WatchResult
runWatchRam watch watching clock api dir = runWatchRamCore watch watching clock api dir `catch` \(e::SomeException) -> do
  _ <- try (recordWithin watchRamJournalCapBytes dir "session-uncertain" (take 4096 (displayException e))) :: IO (Either SomeException ())
  throwIO e

runWatchRamCore :: WordWatch -> IO () -> Clock -> UsbApi -> FilePath -> IO WatchResult
runWatchRamCore watch watching clock api dir = do
  let windows = wordWindows watch
  s <- newSession clock api dir watchRamJournalCapBytes (watchRamDeadlineMs watch)
  held <- newHeld
  openedSession <- newIORef Nothing
  completed <- newIORef (0::Int)
  note s "prepared" ("watch-ram;windows="++show (length windows)++";seconds="++show (wordSeconds watch)++";writes=none")
  mask $ \restore -> do
    result <- try $ restore $ do
      device <- acquireDevice s held
      let input = inputEndpoint (descriptors device)
          output = outputEndpoint (descriptors device)
      _ <- tx s (P.controlTransfer (P.control 0xc0 8 0)) 12
      reply <- tx s (P.BulkIn input 8) 8
      let sid = fromIntegral (reply!!0) + 256*fromIntegral (reply!!1)
          stop label response reason = do
            note s "watch-ram-stop" (label++";reply="++P.hexBytes response++";"++reason)
            P.reject reason
      writeIORef openedSession (Just (device,sid))
      unless (drop 2 reply == openReplyTail)
        (stop "open" reply ("the C0 reply tail "++P.hexBytes (drop 2 reply)++" differs from the constant "++P.hexBytes openReplyTail))
      _ <- tx s (P.controlTransfer (P.control 0xd0 32 sid)) 12
      _ <- tx s (P.BulkOut output P.identityPacket) 32
      _ <- tx s (P.controlTransfer (P.control 0xd1 128 sid)) 12
      identity <- tx s (P.BulkIn input 128) 128
      model <- either (stop "identity" identity) pure (P.decodeProduct identity)
      note s "identity" model
      _ <- tx s (P.controlTransfer (P.control 0xd0 readRequestBytes sid)) 12
      _ <- tx s (P.BulkOut output (readRequestFrame gateWindow)) readRequestBytes
      _ <- tx s (P.controlTransfer (P.control 0xd1 readReplyBytes sid)) 12
      configReply <- tx s (P.BulkIn input readReplyBytes) readReplyBytes
      config <- either (stop "config-000000" configReply) pure (decodeReadReply gateWindow configReply)
      writePrivateBytes (dir </> "config-000000.bin") (B.pack config)
      note s "window-complete" ("config-000000;sha256="++sha256 (B.pack config))
      when (config !! gateIndex == 0)
        (stop "gate" [] "0xf7 reads 0x00: function 2 answers (1,0xffff) while it is zero; no RAM request sent")
      let requests = [ ( window
                       , [ (P.controlTransfer (P.control 0xd0 debugRequestBytes sid), 12)
                         , (P.BulkOut output (routeRequestFrame (routeWindowAddress window) size), debugRequestBytes)
                         , (P.controlTransfer (P.control 0xd1 (routeReplyBytes size) sid), 12) ]
                       , P.BulkIn input (routeReplyBytes size) )
                     | window <- windows, let size = routeWindowBytes window ]
      usbFailed <- newIORef False
      let reported = api { usbTransfer = \packet ms ->
            usbTransfer api packet ms `catch` \(e::SomeException) -> do
              when (isNothing (fromException e :: Maybe SomeAsyncException)) (writeIORef usbFailed True)
              throwIO e }
          quiet = s { sessionOutcomes = FailingOutcomes, sessionApi = reported }
          usbReject reason = writeIORef usbFailed True >> P.reject reason
          -- One transfer of a round, without a line for its success.
          transfer packet count = do
            ms <- remaining clock (sessionDeadline s)
            before <- nowNS clock
            (n,bytes) <- dispatchTransfer quiet packet (min ms transferTimeoutMs)
            after <- nowNS clock
            when (after >= before + fromIntegral transferTimeoutMs*1000000) (usbReject ("dispatch "++show packet++" deadline exceeded"))
            unless (n == count) (usbReject ("short/partial/oversized transfer: count "++show n++" of "++show count++"; no retry"))
            pure (after,bytes)
      planTick <- nowNS clock
      recordBatchWithin watchRamJournalCapBytes dir "outgoing-before-dispatch"
        [ (show planTick, show packet++";bytes="++P.hexBytes (frameOf packet)) | (_,packets,_) <- requests, (packet,_) <- packets ]
      note s "rounds-start" ("clock-ns="++show planTick++";every round sends the "++show (length windows)++" windows' frames of outgoing.v1 again")
      let end = planTick + fromIntegral (wordSeconds watch)*1000000000
      withPrivateOutput (dir </> roundsFile) $ \append -> do
        let line :: Int -> Word64 -> [(String,Word64,String)] -> IO ()
            line number started samples = append (C.pack (show (1::Int,number,started,samples)++"\n"))
            rounds number = do
              started <- nowNS clock
              if started >= end then pure TimeUp else do
                samples <- newIORef []
                outcome <- try $ forM_ requests $ \(window,packets,replyPacket) -> do
                  forM_ packets (uncurry transfer)
                  (arrived,bytes) <- transfer replyPacket (routeReplyBytes (routeWindowBytes window))
                  payload <- either (stop ("round-"++show number) bytes) pure
                    (decodeRouteReply (routeWindowAddress window) (routeWindowBytes window) bytes)
                  modifyIORef' samples (++[("0x"++probeName (routeWindowAddress window),arrived,P.hexBytes payload)])
                values <- readIORef samples
                unless (null values) (line number started values)
                case outcome of
                  Left (e::SomeException) -> do
                    usb <- readIORef usbFailed
                    outstanding <- readIORef (sessionUnreturned s)
                    let reason = takeWhile (/= '\n') (displayException e)
                    unless (usb && number > 1) (throwIO e)
                    pure (maybe (ReadFailed reason) (const (CallOutstanding reason)) outstanding)
                  Right () -> do
                    writeIORef completed number
                    when (number == 1) watching
                    rounds (number+1)
        rounds 1
    errors <- newIORef ([] :: [String])
    let attempt label action = action `catch` \(e::SomeException) -> modifyIORef' errors (++[label++": "++displayException e])
    opened <- readIORef openedSession
    attempt "protocol close" $ case opened of
      Nothing -> note s "cleanup-unavailable" "unknown SID; no invented C4"
      Just (device,sid) -> do
        _ <- tx s (P.controlTransfer (P.control 0xc4 2 sid)) 12
        _ <- tx s (P.BulkIn (inputEndpoint (descriptors device)) 2) 2
        note s "close-reply" "opaque bytes; stock restoration unobserved"
    releaseHeld held api (\label action -> attempt label (bounded s label action))
    failures <- readIORef errors
    done <- readIORef completed
    case (result,failures) of
      (Left (e::SomeException),[]) -> throwIO e
      (Left e,_:_) -> P.reject ("cleanup uncertain: "++show failures++"; after: "++displayException e)
      (Right TimeUp,_:_) -> P.reject ("cleanup uncertain: "++show failures)
      (Right ended,_) -> do
        let watched = WatchResult done ended failures
        note s "watch-ram-complete-stock-unverified" (take 4096 (watchRamResultLine watched))
        pure watched
  where
    frameOf packet = case packet of
      P.ControlWrite _ _ _ _ bytes -> bytes
      P.BulkOut _ bytes -> bytes
      P.BulkIn _ _ -> []
      P.ControlRead {} -> []
