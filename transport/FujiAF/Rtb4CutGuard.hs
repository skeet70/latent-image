{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4CutGuard
  ( BootTime(..), hostBootTime, CutWindow, cutWindow
  , DeliveredCutNotice, deliverCutNotice
  , TimeBounds, timeBounds, ClosureTiming(..), witnessedClosureInOrder
  , ReadPhase(..), ControllerRead(..), CutOwner(..), CutCause(..), FirstRequest(..)
  , CutGuard, withCutGuard, awaitFirstRequest, awaitCut, abortCut, awaitRevocation, cutPending
  ) where

import Control.Concurrent (MVar, forkIO, forkIOWithUnmask, killThread, modifyMVarMasked_, newEmptyMVar, newMVar, putMVar,
  readMVar, threadDelay, tryPutMVar, withMVar)
import Control.Exception (IOException, bracket, bracket_, catch, mask, try)
import Control.Monad (unless, void, when)
import Data.Word (Word64)
import FujiAF.Big45Usb (bootNanoseconds)
import FujiAF.Rtb4PacketAuthority (AttachmentEpoch(..), StageGrant, awaitStageStop, stageStopRequested)

newtype BootTime = BootTime Word64 deriving (Eq, Ord, Show)

hostBootTime :: IO BootTime
hostBootTime = BootTime <$> bootNanoseconds

data CutWindow = CutWindow !BootTime !BootTime

cutWindow :: BootTime -> BootTime -> Maybe CutWindow
cutWindow first hard
  | first < hard = Just (CutWindow first hard)
  | otherwise = Nothing

newtype DeliveredCutNotice = DeliveredCutNotice BootTime

-- The publisher must return only after the notice is available to the operator.
deliverCutNotice :: IO BootTime -> IO () -> IO (Maybe DeliveredCutNotice)
deliverCutNotice clock publish = do
  publish
  (Just . DeliveredCutNotice <$> clock) `catch` \(_ :: IOException) -> pure Nothing

data TimeBounds = TimeBounds !BootTime !BootTime

-- Inclusive bounds in host BOOTTIME after accounting for witness clock uncertainty.
timeBounds :: BootTime -> BootTime -> Maybe TimeBounds
timeBounds earliest latest
  | earliest <= latest = Just (TimeBounds earliest latest)
  | otherwise = Nothing

data ClosureTiming = ClosureTiming
  { supplyCutBounds :: !TimeBounds
  , usbDetachBounds :: !TimeBounds
  }

witnessedClosureInOrder :: CutWindow -> DeliveredCutNotice -> BootTime -> ClosureTiming -> Bool
witnessedClosureInOrder (CutWindow _ hard) (DeliveredCutNotice delivered) now
  (ClosureTiming (TimeBounds firstCut lastCut) (TimeBounds firstDetach lastDetach)) =
  delivered < firstCut && lastCut < hard && lastCut < firstDetach && lastDetach <= now

data ReadPhase = AwaitingRead | Submitted | Sealed | Faulted deriving (Eq, Show)
data ControllerRead = ControllerRead !AttachmentEpoch !ReadPhase deriving (Eq, Show)

data CutOwner = CutOwner
  { observeController :: IO ControllerRead
  , revokeController :: IO ()
  }

data CutCause = ExchangeSealed | FirstRequestExpired | PowerDeadlineExpired
  | ControllerFault | UnexpectedControllerPhase | ObservationLost | ClockLost
  | OperatorAborted | PacketStopped | SupervisorEnded
  deriving (Eq, Show)

data Flight = BeforeEpoch | BeforeRequest | Reading deriving (Eq)
data Status = Live !Flight | Cutting

data FirstRequest = ReadSubmitted | CutBeforeSubmission deriving (Eq, Show)
data Revocation = KeepSealed | Revoke

data CutGuard = CutGuard !(MVar Status) !(MVar FirstRequest) !(MVar CutCause) !(MVar Revocation) !(MVar (Either IOException ()))

awaitFirstRequest :: CutGuard -> IO FirstRequest
awaitFirstRequest (CutGuard _ first _ _ _) = readMVar first

awaitCut :: CutGuard -> IO CutCause
awaitCut (CutGuard _ _ reason _ _) = readMVar reason

awaitRevocation :: CutGuard -> IO (Either IOException ())
awaitRevocation (CutGuard _ _ _ _ result) = readMVar result

cutPending :: CutGuard -> IO Bool
cutPending (CutGuard status _ _ _ _) = withMVar status $ \case
  Live _ -> pure False
  Cutting -> pure True

abortCut :: CutGuard -> IO ()
abortCut guard = trigger guard OperatorAborted

publishCut :: CutGuard -> CutCause -> IO Status
publishCut (CutGuard _ first reason revoke _) cause = do
  _ <- tryPutMVar first (if cause == ExchangeSealed then ReadSubmitted else CutBeforeSubmission)
  _ <- tryPutMVar reason cause
  when (cause /= ExchangeSealed) (void (tryPutMVar revoke Revoke))
  pure Cutting

trigger :: CutGuard -> CutCause -> IO ()
trigger guard@(CutGuard status _ _ revoke _) cause = modifyMVarMasked_ status $ \state -> case state of
  Cutting | cause == SupervisorEnded -> void (tryPutMVar revoke KeepSealed) >> pure Cutting
  _ -> publishCut guard cause

observe :: CutGuard -> CutWindow -> AttachmentEpoch -> BootTime -> Maybe ControllerRead -> IO ()
observe guard@(CutGuard status firstObserved _ _ _) (CutWindow first hard) expected@(AttachmentEpoch epoch) now observation =
  modifyMVarMasked_ status $ \case
    Cutting -> pure Cutting
    Live flight
      | now >= hard -> publishCut guard PowerDeadlineExpired
      | flight /= Reading && now >= first -> publishCut guard FirstRequestExpired
      | otherwise -> case observation of
          Nothing -> pure (Live flight)
          Just (ControllerRead current Faulted)
            | current == expected || current == previous -> publishCut guard ControllerFault
          Just (ControllerRead current phase)
            | current == expected -> case phase of
                AwaitingRead | flight /= Reading -> pure (Live BeforeRequest)
                Submitted -> void (tryPutMVar firstObserved ReadSubmitted) >> pure (Live Reading)
                Sealed -> publishCut guard ExchangeSealed
                _ -> changed
            | current == previous && flight == BeforeEpoch && phase == previousPhase -> pure (Live flight)
          _ -> changed
  where
    previous = AttachmentEpoch (epoch - 1)
    previousPhase = if epoch == 1 then AwaitingRead else Sealed
    changed = publishCut guard UnexpectedControllerPhase

withWorker :: IO () -> IO a -> IO a
withWorker worker action = bracket (forkIOWithUnmask (\unmask -> unmask worker))
  (void . forkIO . killThread) (const action)

withCutGuard :: IO BootTime -> CutWindow -> CutOwner -> StageGrant -> AttachmentEpoch -> (CutGuard -> IO a) -> IO a
withCutGuard clock window owner grant expected@(AttachmentEpoch epoch) action = mask $ \restore -> do
  unless (epoch > 0) (ioError (userError "RTB4 cut guard needs an armed epoch"))
  guard@(CutGuard _ _ _ revoke revokedResult) <-
    CutGuard <$> newMVar (Live BeforeEpoch) <*> newEmptyMVar <*> newEmptyMVar <*> newEmptyMVar <*> newEmptyMVar
  let tick observed = (clock >>= \now -> observe guard window expected now observed)
        `catch` \(_ :: IOException) -> trigger guard ClockLost
      untilCut step = do
        cutting <- cutPending guard
        unless cutting (step >> threadDelay 20000 >> untilCut step)
      monitor = untilCut (tick Nothing)
      sample = untilCut (observeController owner >>= tick . Just)
        `catch` \(_ :: IOException) -> trigger guard ObservationLost
      stopped = awaitStageStop grant >> trigger guard PacketStopped
      checkGrant = do
        revoked <- stageStopRequested grant
        when revoked (trigger guard PacketStopped)
      finish = checkGrant >> trigger guard SupervisorEnded
  checkGrant
  tick Nothing
  _ <- forkIOWithUnmask $ \unmask -> unmask $ readMVar revoke >>= \case
    Revoke -> try (revokeController owner) >>= putMVar revokedResult
    KeepSealed -> pure ()
  bracket_ (pure ()) finish $
    withWorker monitor $ withWorker sample $ withWorker stopped $ restore (action guard)
