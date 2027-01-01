module FujiAF.Big45Guard
  ( Sitting(..), Limits(..), Nanoseconds(..), OperatorCommand(..), Notice(..)
  , Reader, runSitting, runGroup, requireReading, whileAdmitting, tightenCutDeadline
  ) where

import Control.Concurrent (forkIO, forkIOWithUnmask, killThread, newEmptyMVar, putMVar, takeMVar, threadDelay, tryPutMVar)
import Control.Exception (IOException, SomeException, bracket, displayException, mask, onException, throwIO, try)
import Control.Monad (unless, void, when)
import Data.IORef (IORef, atomicModifyIORef', newIORef, readIORef, writeIORef)
import Data.Word (Word64)
import System.Directory (createDirectory, doesPathExist, removeDirectory)
import System.Exit (ExitCode(..))
import System.IO (IOMode(WriteMode), hClose, hPutStrLn, withFile)
import System.IO.Error (isDoesNotExistError)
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

data Sitting = Sitting
  { quarantine :: FilePath
  , limits :: Limits
  , clock :: IO Nanoseconds
  , operatorCommand :: IO OperatorCommand
  , report :: Notice -> IO ()
  , withDetachWatch :: (IO () -> IO ()) -> IO ()
  , usbClear :: IO Bool
  , attestGroupGone :: ProcessGroupID -> IO Bool
  }

data Group = Group ProcessGroupID ProcessHandle

data Slot = Idle | Launching | Running Group

data Completion = Accepted | Aborted deriving (Eq)

data Phase = Normal | Passed | Freezing | Cutting !Nanoseconds !Completion String

data State = State !Phase !Slot !(Maybe Nanoseconds)

data Reader = Reader !(IORef State) !(IORef (Maybe Nanoseconds)) !(IORef Nanoseconds) (IO Nanoseconds)

plus :: Nanoseconds -> Nanoseconds -> Nanoseconds
plus (Nanoseconds n) (Nanoseconds d) = Nanoseconds (n + d)

reading :: Phase -> Bool
reading Normal = True
reading Freezing = True
reading _ = False

requireReading :: Reader -> IO ()
requireReading (Reader state _ hardLimit clockNow) = do
  time <- clockNow
  limit <- readIORef hardLimit
  State phase _ _ <- readIORef state
  unless (reading phase && time < limit) (throwIO (userError "BIG45 reader is disarmed"))

whileAdmitting :: Reader -> Nanoseconds -> IO a -> IO a
whileAdmitting reader@(Reader _ admission _ now) duration action = do
  end <- (`plus` duration) <$> now
  writeIORef admission (Just end)
  result <- action
  time <- now
  when (time >= end) (throwIO (userError "USB admission deadline reached"))
  requireReading reader
  writeIORef admission Nothing
  pure result

tightenCutDeadline :: Reader -> Nanoseconds -> IO ()
tightenCutDeadline (Reader _ _ hardLimit _) earliest =
  atomicModifyIORef' hardLimit (\current -> (min current earliest, ()))

bg :: IO () -> IO () -> IO ()
bg task body = bracket (forkIOWithUnmask (\unmask -> unmask task)) (void . forkIO . killThread) (const body)

tryIO :: IO a -> IO (Either IOException a)
tryIO = try

withSignals :: IO () -> IO a -> IO a
withSignals stop action = foldr handle action [sigINT, sigTERM, sigHUP]
  where handle signal inner = bracket (installHandler signal (Catch stop) Nothing)
          (\previous -> installHandler signal previous Nothing) (const inner)

runSitting :: Sitting -> (Reader -> IO ()) -> (Reader -> IO ()) -> IO ()
runSitting sitting normal freeze = do
  createDirectory (quarantine sitting) `onException` report sitting AttachBlocked
  state <- newIORef (State Normal Idle Nothing)
  armed <- newEmptyMVar
  wake <- newEmptyMVar
  admission <- newIORef Nothing
  hardLimit <- newIORef (powerDeadline (limits sitting))
  let reader = Reader state admission hardLimit (clock sitting)
      limit = limits sitting
      notify = report sitting
      stop requested reason = do
        now <- clock sitting
        due <- readIORef hardLimit
        first <- atomicModifyIORef' state $ \s@(State phase slot ack) -> case phase of
          Cutting{} -> (s, False)
          Passed | now < due -> (State (Cutting now requested reason) slot ack, True)
          _ -> (State (Cutting now Aborted reason) slot ack, True)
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
          CutReported -> do
            now <- clock sitting
            atomicModifyIORef' state $ \(State phase slot ack) ->
              let reported = Just (maybe now id ack)
              in case phase of
                Cutting{} -> (State phase slot reported, ())
                _ -> (State (Cutting now Aborted "owner reported an early supply cut") slot reported, ())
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
          Cutting start completion reason -> close start completion reason
          _ -> void (timeout 10000 (takeMVar wake)) >> untilCut
      close start completion reason = do
        proof <- newIORef False
        let deadline = start `plus` reapWindow limit
            ownerDeadline = start `plus` ownerReportWindow limit
            disarm = do
              State _ slot _ <- readIORef state
              case slot of
                Idle -> markGone
                Launching -> retry disarm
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
            finish shown = do
              now <- clock sitting
              State _ _ cutReported <- readIORef state
              gone <- readIORef proof
              due <- readIORef hardLimit
              let reported = maybe False (const True) cutReported
                  reportedBy hard = maybe False (< min hard ownerDeadline) cutReported
                  blocked = now >= deadline && not gone
                  (shownReport, shownGone, shownBlock) = shown
              when (reported && not shownReport) (notify CutAcknowledged)
              when (gone && not shownGone) (notify GroupGone)
              clear <- if reportedBy due && gone && now < ownerDeadline then usbClear sitting else pure False
              confirmed <- clock sitting
              finalDue <- readIORef hardLimit
              let late = reported && not (reportedBy finalDue)
                  noClearance = blocked || late || confirmed >= ownerDeadline
              when (noClearance && not shownBlock) (notify AttachBlocked)
              if clear && not noClearance then do
                removeDirectory (quarantine sitting)
                notify SittingClosed
                when (completion == Aborted) (throwIO (userError reason))
              else if (late && gone) || (blocked && reported) || confirmed >= ownerDeadline then
                throwIO (userError (if late then "BIG45 owner cut report missed the deadline; quarantine retained"
                                   else "BIG45 clearance incomplete; quarantine retained"))
              else threadDelay 10000 >> finish (reported, gone, noClearance)
        bg disarm $ notify (CutRequired reason) >> finish (False, False, False)
  withSignals (stop Aborted "host interrupted") $
    bg (onFailure "USB monitor failed: " (withDetachWatch sitting $ \watch ->
      putMVar armed () >> watch >> stop Aborted "USB detached")) $
      bg (onFailure "operator input failed: " operate) $
        bg (onFailure "stock route failed: " (takeMVar armed >> requireReading reader >> normal reader >> complete)) untilCut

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
runGroup reader@(Reader state _ _ _) executable args logPath = do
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
        (requireReading reader >> hPutStrLn permit "start" >> hClose permit) `onException` void (tryIO (hClose permit))
        restore wait
      _ -> do
        mapM_ hClose input
        throwIO (userError "BIG45 reader group identity unavailable")
