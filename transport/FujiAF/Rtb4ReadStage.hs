{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4ReadStage
  ( ReadStage(..), StagePlan, stagePlanIdentity, prepareStockPre, prepareGuardedRtb4, prepareStockPost
  , StageOwner(..), StageLease, LeaseControl(..), issueStageLease, fenceLease, abortUnusedLease, TransferMillis(..), EndLease(..)
  , IdleWindow(..), IdleDecision(..), FreezeSkip(..), StageStop(..), LeasedRead(..)
  , LeaseRefusal(..), ReadVerdict(..), StageVerdict(..), SoftwareDrain(..), LeaseEnd(..)
  , StageResult(..), StageArchives(..), runReadStage
  ) where

import Control.Exception (Handler(..), IOException, catches, displayException, mask, onException)
import Control.Monad (unless, void, when)
import Data.IORef (IORef, atomicModifyIORef', newIORef)
import Data.Word (Word8)
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive (AcceptedStockPre, PrecheckDigest, acceptedPrecheckDigest, stockEndpointPairSupported)
import FujiAF.PlanDocument (privateRegular, readRoutePlanFileWithBytes)
import FujiAF.ReadRam
  ( LeasedRead(..), RamWatch, ReadArchiveId, mkRamWatch, readArchiveIdentity, readRamJournalCapBytes
  , runLeasedReadRam, singlePass )
import FujiAF.SHA256 (sha256)
import FujiAF.Transport (Clock, Descriptors, inputEndpoint, outputEndpoint)
import System.FilePath ((</>), isAbsolute)
import System.Posix.Directory (createDirectory)

data ReadStage = StockPre | GuardedRtb4 !PrecheckDigest | StockPost !PrecheckDigest
  deriving (Eq, Show)

data StagePlan = StagePlan !ReadStage !RamWatch

stagePlanIdentity :: StagePlan -> ReadStage
stagePlanIdentity (StagePlan stage _) = stage

data PlanIdentity = StockG1 | GuardedReceipt

prepare :: ReadStage -> PlanIdentity -> FilePath -> IO StagePlan
prepare stage plan path = do
  (bytes, windows) <- readRoutePlanFileWithBytes path
  let (digest, count) = case plan of
        StockG1 -> ("920ca56df8c7467554f7a4ea63eac2139412f622d3083095fa68f3d5b562da07", 20)
        GuardedReceipt -> ("acee3305ee12f9c2b44ece37b7e7b6ad9b16ca57ebf8e97869dcdbe5979d04f7", 71)
  unless (length windows == count && sha256 bytes == digest) (P.reject "RTB4 stage plan differs from the reviewed plan")
  StagePlan stage <$> either P.reject pure (mkRamWatch windows singlePass)

prepareStockPre :: FilePath -> IO StagePlan
prepareStockPre = prepare StockPre StockG1

prepareGuardedRtb4 :: AcceptedStockPre -> FilePath -> IO StagePlan
prepareGuardedRtb4 accepted = prepare (GuardedRtb4 (acceptedPrecheckDigest accepted)) GuardedReceipt

prepareStockPost :: AcceptedStockPre -> FilePath -> IO StagePlan
prepareStockPost accepted = prepare (StockPost (acceptedPrecheckDigest accepted)) StockG1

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
data LeaseControl = LeaseControl
  { claimIdle :: IdleWindow -> IO IdleDecision
  , submitRead :: LeasedRead -> P.Transfer -> TransferMillis -> IO (Int, [Word8])
  , endLease :: EndLease -> IO LeaseEnd
  }

data StageLease = StageLease !ReadStage !(IORef LeaseUse) !Descriptors !LeaseControl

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
        endLease control ending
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

supportedEndpoints :: ReadStage -> Descriptors -> Bool
supportedEndpoints (GuardedRtb4 _) _ = True
supportedEndpoints _ descriptor = stockEndpointPairSupported (inputEndpoint descriptor, outputEndpoint descriptor)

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
                | not (supportedEndpoints stage descriptor) -> RefusedLease UnsupportedStockEndpoints <$> drain ReadAborted
          Fresh -> do
            let readArchive purpose directory = (do
                  createDirectory directory 0o700
                  count <- runLeasedReadRam purpose watch clock descriptor
                    (\packet ms -> submitRead control purpose packet (TransferMillis ms)) directory
                  let load name = privateRegular "RTB4 archive journal" (directory </> name) (readRamJournalCapBytes watch)
                  identity <- readArchiveIdentity <$> load "journal.v1" <*> load "outgoing.v1"
                  pure (ArchiveCaptured count identity)
                  ) `catches`
                  [ Handler (pure . ArchiveUncertain . displayException :: IOException -> IO ReadVerdict)
                  , Handler (\(P.BrokerFailure detail) -> pure (ArchiveUncertain detail))
                  ]
                idle window = claimIdle control window `catches`
                  [ Handler (pure . StopStage . IdleClaimUncertain . displayException :: IOException -> IO IdleDecision)
                  , Handler (\(P.BrokerFailure detail) -> pure (StopStage (IdleClaimUncertain detail)))
                  ]
                freeze = FreezeVerdict <$> readArchive FreezeRead frozen
                normalRead = readArchive NormalRead normal >>= \case
                  incomplete@ArchiveUncertain{} -> pure (NormalVerdict incomplete)
                  captured@ArchiveCaptured{} -> idle AfterNormal >>= \case
                    CompleteNormal -> pure (NormalVerdict captured)
                    BeginFreeze -> freeze
                    StopStage reason -> pure (StageStopped reason)
                    BeginNormal -> pure (StageStopped InvalidIdleDecision)
                run = idle BeforeNormal >>= \case
                  BeginNormal -> normalRead
                  BeginFreeze -> freeze
                  StopStage reason -> pure (StageStopped reason)
                  CompleteNormal -> pure (StageStopped InvalidIdleDecision)
            verdict <- restore run `onException` drain ReadAborted
            ended <- drain $ case verdict of
              NormalVerdict ArchiveCaptured{} -> ReadComplete
              _ -> ReadAborted
            let terminalVerdict = case (verdict, ended) of
                  (FreezeVerdict{}, _) -> verdict
                  (_, LeaseEndedAfterSkippedFreeze why _) -> StageStopped (FreezeSkipped why)
                  _ -> verdict
            pure (StageFinished stage terminalVerdict ended)
