module ExactSdSupervisor (DeadlineMicros(..), supervise) where

import Control.Concurrent (myThreadId, threadDelay, throwTo)
import Control.Exception (AsyncException(UserInterrupt), IOException, SomeException, bracket, displayException, finally, fromException, mask, mask_, onException, try)
import Control.Monad (unless, void)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.IORef (newIORef, readIORef, writeIORef)
import GHC.Clock (getMonotonicTimeNSec)
import Data.Word (Word64)
import System.Exit (ExitCode(ExitSuccess))
import System.IO (hClose)
import System.Posix.IO (closeFd, createPipe, fdToHandle)
import System.Posix.Process (ProcessStatus(Exited), forkProcess, getProcessStatus)
import System.Posix.Signals (Handler(Catch, Default), Signal, installHandler, sigCHLD, sigINT, sigKILL, sigTERM, signalProcess)
import System.Timeout (timeout)

newtype DeadlineMicros = DeadlineMicros Int

resultCap :: Int
resultCap = 16384

withHandler :: Signal -> Handler -> IO a -> IO a
withHandler signal handler action = bracket (installHandler signal handler Nothing)
  (\previous -> void (installHandler signal previous Nothing)) (const action)

supervise :: DeadlineMicros -> IO B.ByteString -> IO B.ByteString
supervise (DeadlineMicros limit) action = mask $ \restore -> do
  unless (limit > 0) (fail "media phase requires a positive deadline")
  caller <- myThreadId
  withHandler sigCHLD Default $
    withHandler sigTERM (Catch (throwTo caller UserInterrupt)) $ do
      started <- getMonotonicTimeNSec
      (inputFd, outputFd) <- createPipe
      input <- fdToHandle inputFd `onException` (closeFd inputFd `finally` closeFd outputFd)
      reaped <- newIORef False
      pid <- forkProcess (do
        void (installHandler sigTERM Default Nothing)
        void (installHandler sigINT Default Nothing)
        hClose input
        bracket (fdToHandle outputFd `onException` closeFd outputFd) hClose $ \output -> do
          outcome <- try (restore action) :: IO (Either SomeException B.ByteString)
          let report = case outcome of
                Right bytes | B.length bytes <= resultCap && not (B.null bytes) -> B.cons 1 bytes
                Right _ -> B.cons 0 (C.pack "media worker did not produce a bounded receipt")
                Left problem -> B.cons 0 (C.pack (take resultCap (displayException problem)))
          B.hPut output report) `onException` (hClose input `finally` closeFd outputFd)
      let reap = mask_ $ do
            status <- getProcessStatus False False pid
            case status of Just _ -> writeIORef reaped True; Nothing -> pure ()
            pure status
          stop = do
            exited <- readIORef reaped
            unless exited $ do
              _ <- try (signalProcess sigKILL pid) :: IO (Either IOException ())
              _ <- try reap :: IO (Either IOException (Maybe ProcessStatus))
              pure ()
          ambiguous reason = do
            stop
            fail (reason ++ "; media worker PID " ++ show pid
              ++ "; verify I/O quiescence before removing the media, retrying or starting another phase")
          waitFor = do
            status <- reap
            maybe (threadDelay 1000 >> waitFor) pure status
          receive = do
            report <- B.hGet input (resultCap + 2)
            unless (B.length report <= resultCap + 1) (fail "media worker exceeded its receipt cap")
            status <- waitFor
            finished <- getMonotonicTimeNSec
            pure (status, report, finished)
      closeFd outputFd `onException` (stop >> hClose input)
      now <- getMonotonicTimeNSec
      let usedMicros = (now - started) `div` 1000
          remaining = if usedMicros >= fromIntegral limit then 0 else limit - fromIntegral usedMicros
      observed <- try (restore (timeout remaining receive) `finally` hClose input)
        :: IO (Either SomeException (Maybe (ProcessStatus, B.ByteString, Word64)))
      case observed of
        Left failure
          | Just UserInterrupt <- fromException failure -> ambiguous "media phase interrupted without a valid receipt"
          | otherwise -> ambiguous ("media supervision failed: " ++ displayException failure)
        Right (Just (Exited ExitSuccess, report, finished))
          | finished - started < fromIntegral limit * 1000 -> case B.uncons report of
              Just (1, bytes) | not (B.null bytes) -> pure bytes
              Just (0, failure) -> fail (C.unpack failure)
              _ -> ambiguous "media worker returned no valid receipt"
        Right (Just (_,_,finished)) | finished - started < fromIntegral limit * 1000 ->
          ambiguous "media worker failed without a valid receipt"
        Right _ -> ambiguous "media phase exceeded its deadline without a valid receipt"
