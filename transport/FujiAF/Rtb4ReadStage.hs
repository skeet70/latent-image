{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4ReadStage
  ( ReadStage(..), StagePlan, stagePlanIdentity, stockPrePlan, stockPostPlan, GuardedPlan, loadGuardedPlan, guardedStagePlan
  , StageOwner(..), StageLease, LeaseControl(..), issueStageLease, fenceLease, abortUnusedLease, TransferMillis(..), EndLease(..)
  , IdleWindow(..), IdleDecision(..), FreezeSkip(..), StageStop(..), LeasedRead(..)
  , LeaseRefusal(..), ReadVerdict(..), StageVerdict(..), SoftwareDrain(..), LeaseEnd(..)
  , StageResult(..), StageArchives(..), runReadStage, runRtb4BenchPass
  ) where

import Control.Exception (Handler(..), IOException, catches, displayException, mask, onException)
import Control.Monad (unless, void, when)
import Data.IORef (IORef, atomicModifyIORef', newIORef)
import Data.Word (Word8)
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive
  (AcceptedStockPre, PrecheckDigest, StockPlan, acceptedPrecheckDigest, stockEndpointPairSupported, stockPlanWatch)
import FujiAF.PlanDocument (privateRegular, readRoutePlanFileWithBytes)
import FujiAF.ReadRam
  ( LeasedRead(..), RamWatch, ReadArchiveId, mkRamWatch, readArchiveIdentity, readRamJournalCapBytes
  , runBenchReadRam, runLeasedReadRam, singlePass )
import FujiAF.SHA256 (sha256)
import FujiAF.Transport (Clock, Descriptors, inputEndpoint, outputEndpoint)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Directory (createDirectory)

data ReadStage = StockPre | GuardedRtb4 !PrecheckDigest | StockPost !PrecheckDigest
  deriving (Eq, Show)

data StagePlan = StagePlan !ReadStage !RamWatch

stagePlanIdentity :: StagePlan -> ReadStage
stagePlanIdentity (StagePlan stage _) = stage

newtype GuardedPlan = GuardedPlan RamWatch

loadGuardedPlan :: FilePath -> IO GuardedPlan
loadGuardedPlan path = do
  (bytes, windows) <- readRoutePlanFileWithBytes path
  unless (length windows == 71 && sha256 bytes == "acee3305ee12f9c2b44ece37b7e7b6ad9b16ca57ebf8e97869dcdbe5979d04f7")
    (P.reject "RTB4 guarded plan differs from the reviewed plan")
  GuardedPlan <$> either P.reject pure (mkRamWatch windows singlePass)

runRtb4BenchPass :: GuardedPlan -> Clock -> Descriptors -> (P.Transfer -> Int -> IO (Int, [Word8])) -> FilePath -> IO Int
runRtb4BenchPass (GuardedPlan watch) = runBenchReadRam watch

stockPrePlan :: StockPlan -> StagePlan
stockPrePlan = StagePlan StockPre . stockPlanWatch

guardedStagePlan :: AcceptedStockPre -> GuardedPlan -> StagePlan
guardedStagePlan accepted (GuardedPlan watch) = StagePlan (GuardedRtb4 (acceptedPrecheckDigest accepted)) watch

stockPostPlan :: AcceptedStockPre -> StockPlan -> StagePlan
stockPostPlan accepted = StagePlan (StockPost (acceptedPrecheckDigest accepted)) . stockPlanWatch

newtype TransferMillis = TransferMillis Int

data EndLease = ReadComplete | ReadAborted deriving (Eq, Show)
data SoftwareDrain = SoftwareDrained | SoftwareDrainUncertain deriving (Eq, Show)
data FreezeSkip = FreezeDuringRead | FreezeAfterFailure | FreezeDetached | FreezeAuthorityLost | FreezeCutDue
  deriving (Eq, Show)
data LeaseEnd = LeaseEnded !SoftwareDrain | LeaseEndedAfterSkippedFreeze !FreezeSkip !SoftwareDrain
  deriving (Eq, Show)
data LeaseRefusal = NoAdmittedAttachment | LeaseStageMismatch | LeaseAlreadyUsed | UnsupportedStockEndpoints
  deriving (Eq, Show)
data IdleWindow = BeforeNormal | AfterNormal deriving (Eq, Show)
data StageStop = StoppedByOwner | InvalidIdleDecision | IdleClaimUncertain !String | FreezeSkipped !FreezeSkip
  deriving (Eq, Show)
data IdleDecision = BeginNormal | BeginFreeze | CompleteNormal | StopStage !StageStop deriving (Eq, Show)
data ReadVerdict = ArchiveCaptured !Int !ReadArchiveId | ArchiveUncertain !String deriving (Eq, Show)
data StageVerdict = NormalVerdict !ReadVerdict | FreezeVerdict !ReadVerdict | StageStopped !StageStop
  deriving (Eq, Show)

data StageResult
  = NotAdmitted !LeaseRefusal
  | RefusedLease !LeaseRefusal !LeaseEnd
  | StageFinished !ReadStage !StageVerdict !LeaseEnd
  deriving (Eq, Show)

data StageArchives = StageArchives { normalArchive :: !FilePath, freezeArchive :: !FilePath }

newtype StageOwner = StageOwner (ReadStage -> IO (Either LeaseRefusal StageLease))

data LeaseUse = Fresh | Spent

-- The owner serializes idle claims, submit and revocation. CompleteNormal seals further claims.
-- A freeze during pending work revokes immediately; ending revokes before drain and reports any intervening stop.
-- ReadComplete means the normal USB exchange ended, not that the archive was accepted.
data LeaseControl = LeaseControl
  { claimIdle :: IdleWindow -> IO IdleDecision
  , submitRead :: LeasedRead -> P.Transfer -> TransferMillis -> IO (Int, [Word8])
  , endLease :: EndLease -> IO LeaseEnd
  }

data StageLease = StageLease !ReadStage !(IORef LeaseUse) !Descriptors !LeaseControl

newtype CaptureFailure = CaptureFailure String
data ReadAttempt = Attempted !LeasedRead !(Either CaptureFailure Int) | Stopped !StageStop

issueStageLease :: ReadStage -> Descriptors -> LeaseControl -> IO StageLease
issueStageLease stage descriptor control = do
  use <- newIORef Fresh
  pure (StageLease stage use descriptor control)

fenceLease :: IO Bool -> IO () -> StageLease -> StageLease
fenceLease stopped signal (StageLease stage use descriptor control) =
  StageLease stage use descriptor control
    { claimIdle = \window -> do
        before <- stopped
        if before then pure stoppedByOwner else do
          decision <- claimIdle control window
          after <- stopped
          pure (if after then stoppedByOwner else decision)
    , submitRead = \purpose transfer duration -> do
        requireActive
        reply <- submitRead control purpose transfer duration
        requireActive
        pure reply
    , endLease = \reason -> do
        revoked <- stopped
        let ending = if revoked then ReadAborted else reason
        when (ending == ReadAborted) signal
        ended <- endLease control ending `onException` signal
        when (ended /= LeaseEnded SoftwareDrained) signal
        pure ended
    }
  where
    stoppedByOwner = StopStage StoppedByOwner
    requireActive = stopped >>= \revoked -> when revoked (P.reject "RTB4 packet stopped")

spendLease :: IORef LeaseUse -> IO LeaseUse
spendLease use = atomicModifyIORef' use (\previous -> (Spent, previous))

drainLease :: LeaseControl -> EndLease -> IO LeaseEnd
drainLease control reason = endLease control reason `catches`
  [ Handler (\(_ :: IOException) -> pure (LeaseEnded SoftwareDrainUncertain))
  , Handler (\(_ :: P.BrokerFailure) -> pure (LeaseEnded SoftwareDrainUncertain))
  ]

abortUnusedLease :: StageLease -> IO ()
abortUnusedLease (StageLease _ use _ control) = mask $ \_ -> spendLease use >>= \case
  Fresh -> void (drainLease control ReadAborted)
  Spent -> pure ()

supportedEndpoints :: Descriptors -> Bool
supportedEndpoints descriptor = stockEndpointPairSupported (inputEndpoint descriptor, outputEndpoint descriptor)

captureErrors :: IO a -> IO (Either CaptureFailure a)
captureErrors operation = (Right <$> operation) `catches`
  [ Handler (\(failure :: IOException) -> pure (Left (CaptureFailure (displayException failure))))
  , Handler (\(P.BrokerFailure detail) -> pure (Left (CaptureFailure detail)))
  ]

runReadStage :: StageOwner -> StagePlan -> Clock -> StageArchives -> IO StageResult
runReadStage (StageOwner acquire) (StagePlan stage watch) clock archives = do
  let normal = normalArchive archives
      frozen = freezeArchive archives
  unless (isAbsolute normal && isAbsolute frozen && normal /= frozen)
    (P.reject "RTB4 needs separate absolute normal and freeze archive paths")
  mask $ \restore -> do
    grant <- acquire stage
    case grant of
      Left refusal -> pure (NotAdmitted refusal)
      Right (StageLease bound use descriptor control) -> do
        let drain = drainLease control
        spendLease use >>= \case
          Spent -> pure (NotAdmitted LeaseAlreadyUsed)
          Fresh | stage /= bound -> RefusedLease LeaseStageMismatch <$> drain ReadAborted
                | not (supportedEndpoints descriptor) -> RefusedLease UnsupportedStockEndpoints <$> drain ReadAborted
          Fresh -> do
            let directory NormalRead = normal
                directory FreezeRead = frozen
                readPass purpose = captureErrors $ do
                  let path = directory purpose
                  createDirectory path 0o700
                  runLeasedReadRam purpose watch clock descriptor
                    (\packet ms -> submitRead control purpose packet (TransferMillis ms)) path
                idle window = either (\(CaptureFailure detail) -> StopStage (IdleClaimUncertain detail)) id
                  <$> captureErrors (claimIdle control window)
                freeze = Attempted FreezeRead <$> readPass FreezeRead
                normalRead = readPass NormalRead >>= \case
                  incomplete@Left{} -> pure (Attempted NormalRead incomplete)
                  captured@Right{} -> idle AfterNormal >>= \case
                    CompleteNormal -> pure (Attempted NormalRead captured)
                    BeginFreeze -> freeze
                    StopStage reason -> pure (Stopped reason)
                    BeginNormal -> pure (Stopped InvalidIdleDecision)
                run = idle BeforeNormal >>= \case
                  BeginNormal -> normalRead
                  BeginFreeze -> freeze
                  StopStage reason -> pure (Stopped reason)
                  CompleteNormal -> pure (Stopped InvalidIdleDecision)
                bindArchive purpose = \case
                  Left failure -> pure (archiveFailure failure)
                  Right count -> do
                    let load name = privateRegular "RTB4 archive journal"
                          (directory purpose </> name) (readRamJournalCapBytes watch)
                    identity <- captureErrors (readArchiveIdentity <$> load "journal.v1" <*> load "outgoing.v1")
                    pure (either archiveFailure (ArchiveCaptured count) identity)
                archiveFailure (CaptureFailure detail) = ArchiveUncertain detail
            attempt <- restore run `onException` drain ReadAborted
            ended <- drain $ case attempt of
              Attempted NormalRead Right{} -> ReadComplete
              _ -> ReadAborted
            verdict <- restore $ case (attempt, ended) of
              (Attempted FreezeRead captured, _) -> FreezeVerdict <$> bindArchive FreezeRead captured
              (_, LeaseEndedAfterSkippedFreeze why _) -> pure (StageStopped (FreezeSkipped why))
              (Attempted NormalRead captured, _) -> NormalVerdict <$> bindArchive NormalRead captured
              (Stopped reason, _) -> pure (StageStopped reason)
            pure (StageFinished stage verdict ended)
