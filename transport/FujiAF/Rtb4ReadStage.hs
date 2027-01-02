{-# LANGUAGE LambdaCase #-}
module FujiAF.Rtb4ReadStage
  ( ReadStage(..), NormalStage, prepareStockPre, prepareGuardedRtb4, prepareStockPost
  , StageOwner(..), StageLease, issueStageLease, TransferMillis(..), EndLease(..)
  , LeaseRefusal(..), ReadVerdict(..), SoftwareDrain(..), StageResult(..), runNormalStage
  ) where

import Control.Exception (Handler(..), IOException, catches, displayException, mask, onException)
import Control.Monad (unless)
import Data.IORef (IORef, atomicModifyIORef', newIORef)
import Data.Word (Word8)
import qualified FujiAF.Broker as P
import FujiAF.BodyBStockArchive (AcceptedStockPre, PrecheckDigest, acceptedPrecheckDigest, stockEndpointPairSupported)
import FujiAF.PlanDocument (readRoutePlanFileWithBytes)
import FujiAF.ReadRam (RamWatch, mkRamWatch, runLeasedReadRam, singlePass)
import FujiAF.SHA256 (sha256)
import FujiAF.Transport (Clock, Descriptors, inputEndpoint, outputEndpoint)
import System.FilePath (isAbsolute)
import System.Posix.Directory (createDirectory)

data ReadStage = StockPre | GuardedRtb4 !PrecheckDigest | StockPost !PrecheckDigest
  deriving (Eq, Show)

data NormalStage = NormalStage !ReadStage !RamWatch

data PlanIdentity = StockG1 | GuardedReceipt

prepare :: ReadStage -> PlanIdentity -> FilePath -> IO NormalStage
prepare stage plan path = do
  (bytes, windows) <- readRoutePlanFileWithBytes path
  let (digest, count) = case plan of
        StockG1 -> ("920ca56df8c7467554f7a4ea63eac2139412f622d3083095fa68f3d5b562da07", 20)
        GuardedReceipt -> ("acee3305ee12f9c2b44ece37b7e7b6ad9b16ca57ebf8e97869dcdbe5979d04f7", 71)
  unless (length windows == count && sha256 bytes == digest) (P.reject "RTB4 stage plan differs from the reviewed plan")
  NormalStage stage <$> either P.reject pure (mkRamWatch windows singlePass)

prepareStockPre :: FilePath -> IO NormalStage
prepareStockPre = prepare StockPre StockG1

prepareGuardedRtb4 :: AcceptedStockPre -> FilePath -> IO NormalStage
prepareGuardedRtb4 accepted = prepare (GuardedRtb4 (acceptedPrecheckDigest accepted)) GuardedReceipt

prepareStockPost :: AcceptedStockPre -> FilePath -> IO NormalStage
prepareStockPost accepted = prepare (StockPost (acceptedPrecheckDigest accepted)) StockG1

newtype TransferMillis = TransferMillis Int

data EndLease = ReadComplete | ReadAborted deriving (Eq, Show)
data SoftwareDrain = SoftwareDrained | SoftwareDrainUncertain deriving (Eq, Show)
data LeaseRefusal = NoAdmittedAttachment | LeaseStageMismatch | LeaseAlreadyUsed | UnsupportedStockEndpoints
  deriving (Eq, Show)
data ReadVerdict = ArchiveCaptured !Int | ArchiveUncertain !String deriving (Eq, Show)
data StageResult
  = NotAdmitted !LeaseRefusal
  | RefusedLease !LeaseRefusal !SoftwareDrain
  | StageFinished !ReadStage !ReadVerdict !SoftwareDrain
  deriving (Eq, Show)

newtype StageOwner = StageOwner (ReadStage -> IO (Either LeaseRefusal StageLease))

data LeaseUse = Fresh | Spent

data StageLease = StageLease
  !ReadStage !(IORef LeaseUse) !Descriptors
  !(P.Transfer -> TransferMillis -> IO (Int, [Word8]))
  !(EndLease -> IO SoftwareDrain)

-- The owner issues this after binding the stage to the active interface. Submit linearizes with revocation; finish revokes before waiting for drain.
issueStageLease :: ReadStage -> Descriptors -> (P.Transfer -> TransferMillis -> IO (Int, [Word8]))
  -> (EndLease -> IO SoftwareDrain) -> IO StageLease
issueStageLease stage descriptor submit finish = do
  use <- newIORef Fresh
  pure (StageLease stage use descriptor submit finish)

supportedEndpoints :: ReadStage -> Descriptors -> Bool
supportedEndpoints (GuardedRtb4 _) _ = True
supportedEndpoints _ descriptor = stockEndpointPairSupported (inputEndpoint descriptor, outputEndpoint descriptor)

runNormalStage :: StageOwner -> NormalStage -> Clock -> FilePath -> IO StageResult
runNormalStage (StageOwner acquire) (NormalStage stage watch) clock directory = do
  unless (isAbsolute directory) (P.reject "The RTB4 stage archive path must be absolute")
  mask $ \restore -> do
    grant <- acquire stage
    case grant of
      Left refusal -> pure (NotAdmitted refusal)
      Right (StageLease bound use descriptor submit finish) -> do
        let drain reason = finish reason `catches`
              [ Handler (\(_ :: IOException) -> pure SoftwareDrainUncertain)
              , Handler (\(_ :: P.BrokerFailure) -> pure SoftwareDrainUncertain)
              ]
        atomicModifyIORef' use (\previous -> (Spent, previous)) >>= \case
          Spent -> pure (NotAdmitted LeaseAlreadyUsed)
          Fresh | stage /= bound -> RefusedLease LeaseStageMismatch <$> drain ReadAborted
                | not (supportedEndpoints stage descriptor) -> RefusedLease UnsupportedStockEndpoints <$> drain ReadAborted
          Fresh -> do
            let readArchive = do
                  createDirectory directory 0o700
                  runLeasedReadRam watch clock descriptor (\packet ms -> submit packet (TransferMillis ms)) directory
            verdict <- (restore (ArchiveCaptured <$> readArchive) `catches`
              [ Handler (pure . ArchiveUncertain . displayException :: IOException -> IO ReadVerdict)
              , Handler (\(P.BrokerFailure detail) -> pure (ArchiveUncertain detail))
              ]) `onException` drain ReadAborted
            drained <- drain $ case verdict of
              ArchiveCaptured _ -> ReadComplete
              ArchiveUncertain _ -> ReadAborted
            pure (StageFinished stage verdict drained)
