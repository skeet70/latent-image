{-# LANGUAGE OverloadedStrings #-}
module FujiAF.Big45Guard
  ( Sitting(..), Limits(..), Nanoseconds(..), OperatorCommand(..), Notice(..), UsbClearance(..)
  , Reader, runSitting, runGroup, requireReading, whileAdmitting, tightenCutDeadline
  ) where

import Control.Concurrent (MVar, forkIO, forkIOWithUnmask, killThread, newChan, newEmptyMVar, newMVar, putMVar, readChan, takeMVar, threadDelay, tryPutMVar, tryTakeMVar, withMVar, writeChan)
import Control.Exception (IOException, SomeException, bracket, bracketOnError, bracket_, displayException, finally, mask, mask_, onException, throwIO, try)
import Control.Monad (forM_, forever, unless, void, when)
import Data.Aeson (encode, object, (.=))
import qualified Data.ByteString.Lazy as B
import Data.IORef (IORef, atomicModifyIORef', newIORef, readIORef, writeIORef)
import Data.Word (Word64)
import System.Directory (createDirectory, doesPathExist, removeDirectory, removeFile, renameFile)
import System.Exit (ExitCode(..))
import System.FilePath (takeDirectory, takeFileName)
import System.IO (BufferMode(NoBuffering), IOMode(WriteMode), hClose, hFlush, hPutStrLn, hSetBuffering, openBinaryTempFile, withFile)
import System.IO.Error (isDoesNotExistError)
import System.Posix.Files (getSymbolicLinkStatus)
import System.Posix.IO (OpenMode(ReadOnly), closeFd, defaultFileFlags, handleToFd, openFd)
import System.Posix.Unistd (fileSynchronise)
import System.Posix.Signals (Handler(Catch), installHandler, nullSignal, sigHUP, sigINT, sigKILL, sigTERM, signalProcessGroup)
import System.Posix.Types (ProcessGroupID)
import System.Process (CreateProcess(..), ProcessHandle, StdStream(..), createProcess, getPid, getProcessExitCode, proc)
import System.Timeout (timeout)

newtype Nanoseconds = Nanoseconds Word64 deriving (Eq, Ord, Show)

data Limits = Limits
  { powerDeadline :: Nanoseconds
  , reapWindow :: Nanoseconds
  , ownerReportWindow :: Nanoseconds
  }

data OperatorCommand = Finish | Freeze | Abort | CutReported deriving (Eq, Show)

data Notice
  = StockPassed
  | FreezeStarted
  | CutRequired String
  | CutAcknowledged
  | GroupGone
  | AttachBlocked
  | SittingClosed
  deriving (Eq, Show)

data UsbClearance = UsbClear | UsbPresent | UsbUncertain deriving (Eq)

data ClearanceProbe = ProbeIdle | ProbePending

data Terminal = Closed | Retained

data Monitor = Watching | MonitorFailed | MonitorSealed deriving (Eq)

data Sitting = Sitting
  { quarantine :: FilePath
  , terminalReport :: FilePath
  , legacyQuarantine :: Maybe FilePath
  , beforePermit :: IO ()
  , limits :: Limits
  , clock :: IO Nanoseconds
  , operatorCommand :: IO OperatorCommand
  , report :: Notice -> IO ()
  , withDetachWatch :: (IO () -> IO ()) -> IO ()
  , usbClear :: IO UsbClearance
  , attestGroupGone :: ProcessGroupID -> IO Bool
  }

data Group = Group ProcessGroupID ProcessHandle

data Slot = Idle | Launching | Running Group

data Completion = Accepted | Aborted deriving (Eq)

data ReportReadiness = InitialReportPending | InitialReportDurable deriving (Eq)

data Phase = Preparing | Normal | Passed | Freezing | Cutting !Nanoseconds !Completion !ReportReadiness String

reportReadiness :: Phase -> ReportReadiness
reportReadiness Preparing = InitialReportPending
reportReadiness Normal = InitialReportDurable
reportReadiness Passed = InitialReportDurable
reportReadiness Freezing = InitialReportDurable
reportReadiness (Cutting _ _ readiness _) = readiness

data State = State !Phase !Slot !(Maybe Nanoseconds)

data Reader = Reader !(IORef State) !(IORef (Maybe Nanoseconds)) !(IORef Nanoseconds) !(MVar ()) Sitting

plus :: Nanoseconds -> Nanoseconds -> Nanoseconds
plus (Nanoseconds n) (Nanoseconds d) = Nanoseconds (n + d)

reading :: Phase -> Bool
reading Normal = True
reading Freezing = True
reading _ = False

requireReading :: Reader -> IO ()
requireReading (Reader state _ hardLimit _ sitting) = do
  time <- clock sitting
  limit <- readIORef hardLimit
  State phase _ _ <- readIORef state
  unless (reading phase && time < limit) (throwIO (userError "BIG45 reader is disarmed"))

whileAdmitting :: Reader -> Nanoseconds -> IO a -> IO a
whileAdmitting reader@(Reader _ admission _ _ sitting) duration action = do
  end <- (`plus` duration) <$> clock sitting
  writeIORef admission (Just end)
  result <- action
  time <- clock sitting
  when (time >= end) (throwIO (userError "USB admission deadline reached"))
  requireReading reader
  writeIORef admission Nothing
  pure result

tightenCutDeadline :: Reader -> Nanoseconds -> IO ()
tightenCutDeadline (Reader _ _ hardLimit gate _) earliest =
  withMVar gate $ \() -> atomicModifyIORef' hardLimit (\current -> (min current earliest, ()))

bg :: IO () -> IO () -> IO ()
bg task body = bracket (forkIOWithUnmask (\unmask -> unmask task)) (void . forkIO . killThread) (const body)

tryIO :: IO a -> IO (Either IOException a)
tryIO = try

withSignals :: IO () -> IO a -> IO a
withSignals stop action = foldr handle action [sigINT, sigTERM, sigHUP]
  where handle signal inner = bracket (installHandler signal (Catch stop) Nothing)
          (\previous -> installHandler signal previous Nothing) (const inner)

syncParent :: FilePath -> IO ()
syncParent path = bracket (openFd (takeDirectory path) ReadOnly defaultFileFlags) closeFd fileSynchronise

writeTerminal :: FilePath -> Terminal -> String -> IO ()
writeTerminal path terminal reason =
  bracketOnError (openBinaryTempFile (takeDirectory path) (takeFileName path)) discard $ \(temp, handle) -> do
    B.hPut handle (encode (object ["closure" .= status, "stop_reason" .= reason]))
    hFlush handle
    bracket (handleToFd handle) closeFd fileSynchronise
    renameFile temp path
    syncParent path
  where
    status :: String
    status = case terminal of
      Closed -> "closed"
      Retained -> "quarantine-retained-or-uncertain"
    discard (temp, handle) = do
      void (tryIO (hClose handle))
      void (tryIO (removeFile temp))

runSitting :: Sitting -> (Reader -> IO ()) -> (Reader -> IO ()) -> IO ()
runSitting sitting normal freeze =
  bracket_ (createDirectory claim) (removeDirectory claim) (runClaimed sitting normal freeze)
  where claim = terminalReport sitting ++ ".claim"

runClaimed :: Sitting -> (Reader -> IO ()) -> (Reader -> IO ()) -> IO ()
runClaimed sitting normal freeze = do
  let marker = quarantine sitting
      closureClaim = marker ++ ".claim"
      terminalPath = terminalReport sitting
  existing <- tryIO (getSymbolicLinkStatus terminalPath)
  case existing of
    Right _ -> throwIO (userError ("BIG45 terminal report already exists: " ++ terminalPath))
    Left failure -> unless (isDoesNotExistError failure) (throwIO failure)
  acquired <- tryIO $ do
    createDirectory closureClaim
    createDirectory marker
    syncParent marker
    forM_ (legacyQuarantine sitting) $ \old -> do
      legacy <- tryIO (getSymbolicLinkStatus old)
      case legacy of
        Right _ -> throwIO (userError "BIG45 legacy quarantine retained")
        Left failure -> unless (isDoesNotExistError failure) (throwIO failure)
  case acquired of
    Left failure -> do
      writeTerminal terminalPath Retained (displayException failure)
      report sitting AttachBlocked
      throwIO failure
    Right () -> pure ()
  gate <- newMVar ()
  state <- newIORef (State Preparing Idle Nothing)
  armed <- newEmptyMVar
  wake <- newEmptyMVar
  admission <- newIORef Nothing
  monitor <- newIORef Watching
  hardLimit <- newIORef (powerDeadline (limits sitting))
  let reader = Reader state admission hardLimit gate sitting
      limit = limits sitting
      notify = report sitting
      stop requested reason = withMVar gate $ \() -> do
        now <- clock sitting
        due <- readIORef hardLimit
        first <- atomicModifyIORef' state $ \s@(State phase slot ack) -> case phase of
          Cutting{} -> (s, False)
          Passed | now < due -> (State (Cutting now requested InitialReportDurable reason) slot ack, True)
          _ -> (State (Cutting now Aborted (reportReadiness phase) reason) slot ack, True)
        when first (void (tryPutMVar wake ()))
      onFailure label action = do
        result <- try action
        case result of
          Left (failure :: SomeException) -> stop Aborted (label ++ displayException failure)
          Right () -> pure ()
      complete = do
        passed <- atomicModifyIORef' state $ \s@(State phase slot ack) -> case phase of
          Normal -> (State Passed slot ack, True)
          _ -> (s, False)
        when passed (notify StockPassed)
      operate = do
        command <- operatorCommand sitting
        case command of
          Abort -> stop Aborted "operator abort"
          Finish -> stop Accepted "operator requested normal cut"
          CutReported -> withMVar gate $ \() -> do
            now <- clock sitting
            atomicModifyIORef' state $ \(State phase slot ack) ->
              let reported = Just (maybe now id ack)
              in case phase of
                Cutting{} -> (State phase slot reported, ())
                _ -> (State (Cutting now Aborted (reportReadiness phase) "owner reported an early supply cut") slot reported, ())
            void (tryPutMVar wake ())
          Freeze -> do
            now <- clock sitting
            due <- readIORef hardLimit
            admitted <- atomicModifyIORef' state $ \s@(State phase slot ack) -> case (phase, slot) of
              (Passed, Idle) | now < due -> (State Freezing slot ack, True)
              _ -> (s, False)
            if admitted then void $ forkIO $ do
              onFailure "freeze attempt failed: " (notify FreezeStarted >> freeze reader)
              stop Aborted "one freeze attempt succeeded"
            else stop Aborted "freeze skipped: normal route not passed or reader not idle"
        operate
      untilCut = do
        now <- clock sitting
        due <- readIORef hardLimit
        when (now >= due) (stop Aborted "power deadline reached")
        readyUntil <- readIORef admission
        when (maybe False (now >=) readyUntil) (stop Aborted "USB admission deadline reached")
        State phase _ _ <- readIORef state
        case phase of
          Cutting start completion readiness reason -> close start completion readiness reason
          _ -> void (timeout 10000 (takeMVar wake)) >> untilCut
      close start completion readiness reason = do
        proof <- newIORef False
        outputFailed <- newIORef False
        pendingOutput <- newIORef (0 :: Int)
        output <- newChan
        probeRequested <- newEmptyMVar
        probeResult <- newEmptyMVar
        let deadline = start `plus` reapWindow limit
            ownerDeadline = start `plus` ownerReportWindow limit
            durableReport = readiness == InitialReportDurable
            disarm = do
              State _ slot _ <- readIORef state
              case slot of
                Idle -> markGone
                Launching -> threadDelay 10000 >> disarm
                Running group@(Group pgid _) -> do
                  void (tryIO (signalProcessGroup sigKILL pgid))
                  awaitProof group
            awaitProof group = do
              gone <- groupGone sitting group
              if gone then markGone else retry (awaitProof group)
            markGone = do
              now <- clock sitting
              when (now < deadline) (atomicModifyIORef' proof (const (True, ())))
            retry action = do
              now <- clock sitting
              when (now < deadline) (threadDelay 10000 >> action)
            notifyClose notice = do
              atomicModifyIORef' pendingOutput (\count -> (count + 1, ()))
              writeChan output $ do
                result <- tryIO (notify notice)
                case result of
                  Left _ -> writeIORef outputFailed True
                  Right () -> pure ()
                atomicModifyIORef' pendingOutput (\count -> (count - 1, ()))
            flushNotices = do
              done <- newEmptyMVar
              writeChan output (putMVar done ())
              void (timeout 100000 (takeMVar done))
            probe = forever $ do
              takeMVar probeRequested
              result <- either (const UsbUncertain) id <$> tryIO (usbClear sitting)
              putMVar probeResult result
            pollProbe ProbeIdle = do
              putMVar probeRequested ()
              pure (UsbPresent, ProbePending)
            pollProbe ProbePending =
              maybe (UsbPresent, ProbePending) (, ProbeIdle) <$> tryTakeMVar probeResult
            finish shown pendingProbe = do
              now <- clock sitting
              State _ _ cutReported <- readIORef state
              gone <- readIORef proof
              due <- readIORef hardLimit
              let reported = maybe False (const True) cutReported
                  reportedBy hard = maybe False (< min hard ownerDeadline) cutReported
                  blocked = now >= deadline && not gone
                  (shownReport, shownGone, shownBlock) = shown
              when (reported && not shownReport) (notifyClose CutAcknowledged)
              when (gone && not shownGone) (notifyClose GroupGone)
              (clear, nextProbe) <- if durableReport && reportedBy due && gone && now < ownerDeadline
                then pollProbe pendingProbe
                else pure (UsbPresent, pendingProbe)
              confirmed <- clock sitting
              finalDue <- readIORef hardLimit
              waitingOutput <- (/= 0) <$> readIORef pendingOutput
              failedOutput <- readIORef outputFailed
              failedMonitor <- (== MonitorFailed) <$> readIORef monitor
              let late = reported && not (reportedBy finalDue)
                  uncertain = failedMonitor || clear == UsbUncertain
                  noClearance = not durableReport || blocked || late || confirmed >= ownerDeadline || failedOutput || uncertain || shownBlock
                  retain = when durableReport (writeTerminal terminalPath Retained reason)
                    `finally` notifyClose AttachBlocked
                  requireTimelyClose = do
                    time <- clock sitting
                    hard <- readIORef hardLimit
                    unless (time < ownerDeadline && reportedBy hard)
                      (throwIO (userError "BIG45 clearance expired during terminal publication"))
              when (noClearance && not shownBlock) retain
              if clear == UsbClear && not noClearance && not waitingOutput then do
                closed <- tryIO $ mask_ $ do
                  writeTerminal terminalPath Closed reason
                  requireTimelyClose
                  removeDirectory marker
                  (do
                    syncParent marker
                    requireTimelyClose
                    sealed <- atomicModifyIORef' monitor $ \evidence -> case evidence of
                      Watching -> (MonitorSealed, True)
                      _ -> (evidence, False)
                    unless sealed (throwIO (userError "BIG45 USB monitor failed during closure"))
                    removeDirectory closureClaim)
                    `onException` (createDirectory marker >> syncParent marker)
                case closed of
                  Left failure -> retain >> throwIO failure
                  Right () -> do
                    notifyClose SittingClosed
                    when (completion == Aborted) (throwIO (userError reason))
              else if ((late || failedOutput || (uncertain && reported)) && (gone || blocked))
                   || ((blocked || not durableReport) && reported) || confirmed >= ownerDeadline then
                throwIO (userError (if late then "BIG45 owner cut report missed the deadline; quarantine retained"
                                   else "BIG45 clearance incomplete; quarantine retained"))
              else threadDelay 10000 >> finish (reported, gone, noClearance) nextProbe
        void (forkIO disarm)
        notifyClose (CutRequired reason)
        bg (forever (readChan output >>= id)) $
          bg probe $
            finish (False, False, False) ProbeIdle `finally` flushNotices
  withSignals (stop Aborted "host interrupted") $
    bg (onFailure "USB monitor failed: " $
      (withDetachWatch sitting $ \watch ->
        putMVar armed () >> watch >> stop Aborted "USB detached")
        `onException` atomicModifyIORef' monitor (\evidence -> case evidence of
          MonitorSealed -> (evidence, ())
          _ -> (MonitorFailed, ()))) $
      bg (onFailure "operator input failed: " operate) $
        bg (onFailure "stock route failed: " $ do
          takeMVar armed
          writeTerminal terminalPath Retained "sitting not yet closed"
          atomicModifyIORef' state $ \s@(State phase slot ack) -> case phase of
            Preparing -> (State Normal slot ack, ())
            _ -> (s, ())
          requireReading reader
          normal reader
          complete) untilCut

systemGroupGone :: ProcessGroupID -> IO Bool
systemGroupGone pgid = do
  probe <- tryIO (signalProcessGroup nullSignal pgid)
  case probe of
    Right () -> pure False
    Left failure | isDoesNotExistError failure -> pure True
                 | otherwise -> throwIO failure

groupGone :: Sitting -> Group -> IO Bool
groupGone sitting (Group pgid child) = do
  ended <- getProcessExitCode child
  case ended of
    Nothing -> pure False
    Just _ -> do
      absent <- systemGroupGone pgid
      if absent then attestGroupGone sitting pgid else pure False

runGroup :: Reader -> FilePath -> [String] -> FilePath -> IO ()
runGroup reader@(Reader state _ _ gate sitting) executable args logPath = do
  exists <- doesPathExist logPath
  when exists (throwIO (userError ("BIG45 stock output already exists: " ++ logPath)))
  withFile logPath WriteMode $ \output -> mask $ \restore -> do
    allowed <- atomicModifyIORef' state $ \s@(State phase slot ack) -> case slot of
      Idle | reading phase -> (State phase Launching ack, True)
      _ -> (s, False)
    unless allowed (throwIO (userError "BIG45 reader launch refused"))
    let idle = atomicModifyIORef' state $ \(State phase _ ack) -> (State phase Idle ack, ())
        launch = createProcess (proc "/bin/sh" (["-c", "IFS= read -r permit && exec \"$@\" </dev/null", "big45-reader", executable] ++ args))
          { std_in = CreatePipe, std_out = UseHandle output, std_err = Inherit, create_group = True }
    (input, _, _, child) <- launch `onException` idle
    identity <- getPid child
    case (input, identity) of
      (Just permit, Just pgid) -> do
        atomicModifyIORef' state $ \(State phase _ ack) -> (State phase (Running (Group pgid child)) ack, ())
        let wait = do
              requireReading reader
              status <- getProcessExitCode child
              case status of
                Nothing -> threadDelay 10000 >> wait
                Just (ExitFailure code) -> throwIO (userError ("BIG45 step failed (" ++ show code ++ "): " ++ executable))
                Just ExitSuccess -> do
                  gone <- systemGroupGone pgid
                  unless gone (throwIO (userError "BIG45 reader left members in its process group"))
                  idle
        (do
          hSetBuffering permit NoBuffering
          restore (beforePermit sitting)
          -- The gate covers one unbuffered write to a new pipe.
          withMVar gate $ \() -> requireReading reader >> hPutStrLn permit "start"
          ) `finally` void (tryIO (hClose permit))
        restore wait
      _ -> do
        mapM_ hClose input
        throwIO (userError "BIG45 reader group identity unavailable")
