{-# LANGUAGE OverloadedStrings #-}
module FujiAF.RamPush
  ( Address(..), WordValue(..), PublicationPhase(..), CoreScope(..), Publication(..)
  , RamPushEntries(..), RamPushManifest(..), RamAllocState(..), RetainedAllocation(..), RamPushState(..)
  , PeerCacheAvailability(..), xm1PeerCacheAvailability
  , RamAllocOutcome(..), RamPushOutcome(..), RamFreeOutcome(..), RamUnloadOutcome(..)
  , RamPushObserver(..)
  , FrozenTask1, Task1Symbols(..), readFrozenTask1, frozenTask1Base, verifyFrozenTask1, consumeTask1Attempt
  , task1PumpCallPayload
  , bootstrapAddress, bootstrapBytes, peerPrepareBytes, freeBootstrapBytes, callbackSlotAddress
  , callbackTablePointerAddress, callbackTableAddress, callbackStockWord
  , queryOutputAddress, configGateIndex, mailboxBytes
  , reviewedAllocationSize, installerAbiVersion, publicationCount, setupCount, activationCount
  , PayloadKind(..), Payload(..), bankD3Payload, bankModal75Payload, bankLifecyclePayload, bankModalLifecyclePayload, bankModalEnginePayload, bankModalRenderPayload, bankModalRenderFramePayload, bankModalValuePayload, classicChromePayload, classicChromeIconPayload, usbTogglePayload, afRingPayload, experimentPayload, payloads, payloadOfSize, payloadPublicationCount, payloadEntries, payloadForManifest
  , emulatorExperimentPayload
  , readRamPushManifest, parseRamPushManifest, readRamPushPrepublication, manifestPropertyCounts, readRamAllocState, readRetainedAllocation, readRamPushState
  , consumedMarkerPath, writeAllocStateFile, writeStateFile
  , ramAllocArguments, ramPushArguments, ramFreeArguments, ramUnloadArguments, ramRelinkArguments
  , ramAllocJournalCapBytes, ramPushJournalCapBytes, ramFreeJournalCapBytes, ramUnloadJournalCapBytes
  , validateReviewedContract, reviewedScopeIdentity, composedAllowlistIdentity, sourceIdentityDifferences, requireReviewedBytes, requireReviewedState, ReviewedContract(..), publicationContractDigest
  , RamPushRelinker(..), RustBankInputs(..), runfilesRelinker, PinnedBuild(..)
  , AllowlistPolicy(..), OverrideReason(..), AllowlistOutcome(..), allowlistReceipt, checkRelinkedBank
  , pinnedReviewedManifest, withPinnedReviewedBuild, withPinnedReviewedBuildUsing, withRelinkedBuildUsing
  , runRamAlloc, runRamAllocWith, runPropertyAllocationWith, runRamPush, runRamPushWith, runRamRelink
  , runRamFree, runRamFreeWith, runRamUnload, runRamUnloadWith
  , Live, openLive, identityAndGate, preflightSlot, bootstrapCall, BootstrapRetarget(..), withBootstrapRetarget, requireGenericCallbackReply, readMemory, writeVerified, cleanupHost
  , Exchange(..), exchangeTransfers, sessionExchanges, bootstrapExchanges, verifiedWriteExchanges, ramJournalCapFor
  ) where

import Control.Exception
import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (Value(..))
import Data.IORef
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as M
import Data.Bits ((.&.), (.|.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.Char (digitToInt)
import Data.List (isPrefixOf, sort)
import Data.Maybe (isNothing)
import Data.Scientific (toBoundedInteger)
import qualified Data.Text as T
import qualified Data.Vector as V
import Data.Word (Word8, Word32, Word64)
import Numeric (readHex, showHex)
import Text.Read (readMaybe)
import System.Directory (createDirectory, createDirectoryIfMissing, doesFileExist, getCurrentDirectory, makeAbsolute, removeDirectoryRecursive, removeFile)
import System.Environment (getExecutablePath, lookupEnv)
import System.Exit (ExitCode(..))
import System.FilePath ((</>), (<.>), makeRelative, takeDirectory)
import System.IO (hClose, openTempFile)
import System.IO.Error (isDoesNotExistError)
import System.Posix.Files (getSymbolicLinkStatus, setFileMode)
import qualified System.Posix.IO as Posix
import System.Posix.Unistd (fileSynchronise)
import System.Process (CreateProcess(cwd, env), proc, readCreateProcessWithExitCode)
import FujiAF.JSON (decodeStrictIntegers, encodeCanonical)
import FujiAF.PlanDocument (privateRegular)
import FujiAF.Read (ReadWindow(..), decodeReadReply, readReplyBytes, readRequestBytes, readRequestFrame)
import FujiAF.SHA256 (sha256)
import FujiAF.StoredGate (openReplyTail)
import FujiAF.Transport
import qualified FujiAF.Broker as P
import RamPushToolchain (RamPushToolchain(..), ramPushToolchain)
import BankAllowlist (Report, checkBankFile, renderFinding, reportValue, violations)
import BankAllowlistComposition (bankAllowlistSourcePaths, composeBankAllowlist)
import qualified Replacement.GeneralHeap.Admission as Heap
import qualified RamPushLayout as Layout
import qualified ExperimentCallLayout as CallLayout

newtype Address = Address { unAddress :: Word32 } deriving (Eq, Ord, Show)
newtype WordValue = WordValue { unWordValue :: Word32 } deriving (Eq, Show)
data PublicationPhase = Setup | Activation deriving (Eq, Show)
data CoreScope = Cpu0 | Cpu1 | Both | UnknownCore deriving (Eq, Show)
data Publication = Publication
  { publicationIndex :: Int
  , publicationPhase :: PublicationPhase
  , publicationAddress :: Address
  , publicationOld :: WordValue
  , publicationNew :: WordValue
  , publicationCore :: CoreScope
  } deriving (Eq, Show)

newtype Task1AttemptId = Task1AttemptId String

data FrozenTask1 = FrozenTask1
  { frozenTask1Id :: Task1AttemptId
  , frozenTask1Base :: Address
  , frozenTask1Manifest :: String
  , frozenTask1Record :: Address
  , frozenTask1Claim :: Address
  }

data Task1Symbols = Task1Symbols
  { task1Record :: Address
  , task1Claim :: Address
  } deriving (Eq, Show)

data Task1Initial = Task1Initial Address Address B.ByteString

data RamPushObserver
  = NoRamPushObserver
  | BeforeRamPublication (IO ())
  | RequireTask1Initial Task1Initial
data RamPushEntries = RamPushEntries
  { installEntry :: Address
  , rollbackEntry :: Address
  , statusEntry :: Address
  } deriving (Eq, Show)
data RamPushManifest = RamPushManifest
  { manifestPath :: FilePath
  , runtimePath :: FilePath
  , manifestDigest :: String
  , sourceIdentity :: [(String,String)]
  , allocationBase :: Address
  , allocationSize :: Int
  , runtimeDigest :: String
  , runtimeBytes :: B.ByteString
  , manifestEntries :: RamPushEntries
  , manifestPublications :: [Publication]
  , manifestBankVariant :: Maybe Layout.BankVariant
  , manifestTask1Symbols :: Maybe Task1Symbols
  } deriving (Eq, Show)
data RamAllocState = RamAllocState
  { allocBase :: Address
  , allocSize :: Int
  , allocCpu0 :: Word32
  , allocTablePointer :: Address
  , allocSlotWord :: WordValue
  , allocBootstrap :: B.ByteString
  , allocGuard :: String
  , allocProduct :: String
  , allocConfigF7 :: Word8
  } deriving (Eq, Show)

-- | An allocation state and the file it was read from.
data RetainedAllocation = RetainedAllocation
  { retainedStatePath :: FilePath
  , retainedAllocation :: RamAllocState
  } deriving (Eq, Show)

data RamPushState = RamPushState
  { stateManifestDigest :: String
  , stateRuntimeDigest :: String
  , stateBase :: Address
  , stateSize :: Int
  , stateEntries :: RamPushEntries
  , statePublications :: [Publication]
  , stateSlotWord :: WordValue
  , stateBootstrap :: B.ByteString
  , stateNonce :: Word32
  , stateBankVariant :: Maybe Layout.BankVariant
  } deriving (Eq, Show)
data PeerCacheAvailability = PeerCacheBound | PeerCacheUnbound deriving (Eq, Show)
data RamAllocOutcome = RamAllocated FilePath | RamAllocRefused String | RamAllocUncertain String deriving (Eq, Show)
data RamPushOutcome = RamPushInstalled FilePath | RamPushRefused String | RamPushUncertain String deriving (Eq, Show)
data RamFreeOutcome = RamFreed | RamFreeRefused String | RamFreeUncertain String deriving (Eq, Show)
data RamUnloadOutcome = RamUnloaded | RamUnloadRefused String | RamUnloadUncertain String deriving (Eq, Show)

xm1PeerCacheAvailability :: PeerCacheAvailability
xm1PeerCacheAvailability = PeerCacheBound

bootstrapAddress, callbackSlotAddress, callbackTablePointerAddress, callbackTableAddress, queryOutputAddress :: Address
bootstrapAddress = Address 0x01469b20
callbackSlotAddress = Address 0x015c22ac
callbackTablePointerAddress = Address 0x0146a0c4
callbackTableAddress = Address 0x015c22a0
queryOutputAddress = Address 0x01469878

callbackStockWord :: WordValue
callbackStockWord = WordValue 0x00dc7874

cacheCleanInvalidate, cacheControl :: Address
cacheCleanInvalidate = Address 0x0061c4f4
cacheControl = Address 0x0061c490

-- | The source identity and publication contract digest a manifest must carry.
-- The camera binary's values are generated from transport/ram-push-review.json
-- and transport/ram-push-cc-review.json.
data ReviewedContract = ReviewedContract
  { reviewedSourceIdentity :: [(String,String)]
  , reviewedPublicationContractDigest :: String
  }

data PayloadKind = RecipeBankD3 | RecipeBankModal75 | RecipeBankLifecycle | RecipeBankModalLifecycle | RecipeBankModal75MenuEngine | ClassicChrome | ClassicChromeIcon | UsbToggle | AfRing | Experiment deriving (Eq, Show)

-- | Where 'withReviewedBuildDirectory' creates a payload's build directory.
data BuildDirectoryParent
  = RunWorkWhenSet
    -- ^ the run's work directory when `run-output` set one, else 'payloadBuildRoot'
  | BuildRootOnly
    -- ^ 'payloadBuildRoot' even inside a run
  deriving (Eq, Show)

-- | What a payload kind's relink links, and the allocation, ABI word, counts
-- and installer start it has.
data Payload = Payload
  { payloadKind :: PayloadKind
  , payloadAllocationSize :: Int
  , payloadAbiVersion :: Word32
  , payloadSetupCount :: Int
  , payloadActivationCount :: Int
  , payloadInstallerStart :: Word32 -> Word32
  -- | The lowest and the worst-case aligned base the reviewed-build check links at.
  , payloadReferenceBases :: (Word32, Word32)
  , payloadRelinkScript :: FilePath
  , payloadRelinkBuilder :: FilePath
  , payloadBuildRoot :: FilePath
  , payloadBuildParent :: BuildDirectoryParent
  , payloadRelinkInputs :: [(String,FilePath)]
  , payloadBankVariant :: Maybe Layout.BankVariant
  }

data AllocationRequest = PayloadAllocation Payload | PropertyAllocation Heap.ArenaLayout

allocationRequestBytes :: AllocationRequest -> Heap.AllocationBytes
allocationRequestBytes (PayloadAllocation payload) = Heap.AllocationBytes (fromIntegral (payloadAllocationSize payload))
allocationRequestBytes (PropertyAllocation _) = Heap.AllocationBytes (fromIntegral propertyAllocationBytes)

bankD3Payload, classicChromePayload, classicChromeIconPayload :: Payload
bankD3Payload = Payload
  { payloadKind = RecipeBankD3
  , payloadAllocationSize = reviewedAllocationSize
  , payloadAbiVersion = installerAbiVersion
  , payloadSetupCount = setupCount
  , payloadActivationCount = activationCount
  , payloadInstallerStart = \base ->
      let minimumName = base + 0xbb00
          candidate = (minimumName .&. 0xffff0000) .|. 0xb784
          nameRecord = if candidate < minimumName then candidate + 0x10000 else candidate
      in (nameRecord + 0x800 + 31) .&. 0xffffffe0
  , payloadReferenceBases = (0x00c40000, 0x00c4fc88)
  , payloadRelinkScript = "build-recipe-bank-ram.sh"
  , payloadRelinkBuilder = "build-recipe-bank"
  , payloadBuildRoot = "private-data/analysis/x-m1-1.50/ram-push"
  , payloadBuildParent = RunWorkWhenSet
  , payloadRelinkInputs =
      [ ("SPEC","private-data/analysis/x-m1-1.50/recipes/bank-spec.json")
      , ("RC0_ID4","private-data/analysis/x-m1-1.50/update/prefix/id4-patched.bin")
      , ("RC0_ID5","private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin")
      , ("RC0_PLAIN","private-data/analysis/x-m1-1.50/lz/plain-01100000.bin")
      , ("CC_PARAMETERS","private-data/analysis/classic-chrome/candidate.json")
      , ("CC_ID4","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-id4.bin")
      , ("CC_ID5","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-id5.bin")
      , ("CC_PLAIN","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-plain.bin")
      ]
  , payloadBankVariant = Just Layout.standardBankVariant
  }

bankModal75Payload :: Payload
bankModal75Payload = bankD3Payload
  { payloadKind = RecipeBankModal75
  , payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalScopedBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalScopedBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-ram.sh"
  , payloadBankVariant = Just Layout.modalScopedBankVariant
  }

bankLifecyclePayload :: Payload
bankLifecyclePayload = bankD3Payload
  { payloadKind = RecipeBankLifecycle
  , payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.lifecycleBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.lifecycleBankVariant
  , payloadRelinkScript = "build-recipe-bank-lifecycle-ram.sh"
  , payloadBankVariant = Just Layout.lifecycleBankVariant
  }

bankModalLifecyclePayload :: Payload
bankModalLifecyclePayload = bankD3Payload
  { payloadKind = RecipeBankModalLifecycle
  , payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalLifecycleBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalLifecycleBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-lifecycle-ram.sh"
  , payloadBankVariant = Just Layout.modalLifecycleBankVariant
  }

-- | The scoped modal75 bank with the owned menu engine's 0x00bf95c8 seam and
-- engine region; host-only, with an owner-built archive.
bankModalEnginePayload :: Payload
bankModalEnginePayload = bankD3Payload
  { payloadKind = RecipeBankModal75MenuEngine
  , payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalEngineBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalEngineBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-engine-ram.sh"
  , payloadBankVariant = Just Layout.modalEngineBankVariant
  }

bankModalRenderPayload :: Payload
bankModalRenderPayload = bankModalEnginePayload
  { payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalRenderBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalRenderBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-render-ram.sh"
  , payloadBankVariant = Just Layout.modalRenderBankVariant
  }

-- | The render package with the owned VGLIB frame step at 0x006d7920 and its larger engine region.
bankModalRenderFramePayload :: Payload
bankModalRenderFramePayload = bankModalEnginePayload
  { payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalRenderFrameBankVariant)
  , payloadSetupCount = Layout.publicationSetupCountFor Layout.modalRenderFrameBankVariant
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalRenderFrameBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-render-frame-ram.sh"
  , payloadBankVariant = Just Layout.modalRenderFrameBankVariant
  }

-- | The scoped modal75 and menu-engine package with the owned value seam.
bankModalValuePayload :: Payload
bankModalValuePayload = bankModalEnginePayload
  { payloadAllocationSize = fromIntegral (Layout.runtimeAllocationSizeFor Layout.modalValueBankVariant)
  , payloadActivationCount = Layout.publicationActivationCountFor Layout.modalValueBankVariant
  , payloadRelinkScript = "build-recipe-bank-modal-value-ram.sh"
  , payloadBankVariant = Just Layout.modalValueBankVariant
  }

-- | reports/classic-chrome-patch.md section 8.2: 84 setup and 47 activation
-- publications; menu/classic_chrome_ram.S takes 0x184 bytes at the base.
classicChromePayload = Payload
  { payloadKind = ClassicChrome
  , payloadAllocationSize = 0x1560
  , payloadAbiVersion = 3
  , payloadSetupCount = 84
  , payloadActivationCount = 47
  , payloadInstallerStart = \base -> (base + 0x184 + 31) .&. 0xffffffe0
  , payloadReferenceBases = (0x00c20000, 0x00c21f88)
  , payloadRelinkScript = "build-classic-chrome-ram.sh"
  , payloadRelinkBuilder = "build-classic-chrome-ram"
  , payloadBuildRoot = "private-data/analysis/classic-chrome-patch/ram-push"
  -- build-classic-chrome-ram.sh refuses an output directory outside this one,
  -- and the Classic Chrome review records pin the script's digest.
  , payloadBuildParent = BuildRootOnly
  , payloadRelinkInputs =
      [ ("CC_PARAMETERS","private-data/analysis/classic-chrome/candidate.json")
      , ("RC0_ID4","private-data/analysis/x-m1-1.50/update/prefix/id4-patched.bin")
      , ("RC0_ID5","private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin")
      , ("RC0_PLAIN","private-data/analysis/x-m1-1.50/lz/plain-01100000.bin")
      , ("RC0_ID2","private-data/analysis/x-m1-1.50/filmsim/id2-00130000.bin")
      , ("CC_ID4","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-id4.bin")
      , ("CC_ID5","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-id5.bin")
      , ("CC_PLAIN","private-data/analysis/classic-chrome-patch/candidate-build-1/patched-plain.bin")
      ]
  , payloadBankVariant = Nothing
  }
-- | The Classic Chrome payload's publications plus the icon's, built by the
-- Classic Chrome relink script with the icon builder; the glyph record and
-- Q arrays follow the installer in the allocation.
classicChromeIconPayload = classicChromePayload
  { payloadKind = ClassicChromeIcon
  , payloadAllocationSize = 0x21fc
  , payloadSetupCount = 100
  , payloadActivationCount = 62
  , payloadRelinkBuilder = "build-classic-chrome-icon-ram"
  , payloadRelinkInputs = payloadRelinkInputs classicChromePayload
      ++ [("RC0_DAT","private-data/analysis/classic-chrome-patch/rc0-regression/FWUP0002.DAT")]
  }

usbTogglePayload :: Payload
usbTogglePayload = Payload
  { payloadKind = UsbToggle
  , payloadAllocationSize = 0xd20
  , payloadAbiVersion = 6
  , payloadSetupCount = 22
  , payloadActivationCount = 1
  , payloadInstallerStart = \base -> (base + 31) .&. 0xffffffe0
  , payloadReferenceBases = (0x00c20000, 0x00c21f88)
  , payloadRelinkScript = "build-usb-toggle-ram.sh"
  , payloadRelinkBuilder = "build-usb-toggle-ram"
  , payloadBuildRoot = "private-data/analysis/usb-toggle/ram-push"
  , payloadBuildParent = RunWorkWhenSet
  , payloadRelinkInputs = [("RC0_ID5","private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin")]
  , payloadBankVariant = Nothing
  }

afRingPayload :: Payload
afRingPayload = Payload
  { payloadKind = AfRing
  , payloadAllocationSize = 0x6800
  , payloadAbiVersion = 5
  , payloadSetupCount = 3
  , payloadActivationCount = 3
  , payloadInstallerStart = \base -> (base + 0x1000 + 31) .&. 0xffffffe0
  , payloadReferenceBases = (0x00c40000, 0x00c4fc88)
  , payloadRelinkScript = "build-af-ring-ram.sh"
  , payloadRelinkBuilder = "build-af-ring-ram"
  , payloadBuildRoot = "private-data/analysis/x-m1-1.50/af-ring/ram-push"
  , payloadBuildParent = RunWorkWhenSet
  , payloadRelinkInputs = [("RC0_ID5","private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin")]
  , payloadBankVariant = Nothing
  }

-- | A developer experiment under experiments/NAME, relinked from the
-- workspace sources with no review record.
experimentPayload :: String -> Payload
experimentPayload name = Payload
  { payloadKind = Experiment
  , payloadAllocationSize = 0x8000
  , payloadAbiVersion = 7
  , payloadSetupCount = 0
  , payloadActivationCount = 0
  , payloadInstallerStart = \base -> (base + 0x5000 + 31) .&. 0xffffffe0
  , payloadReferenceBases = (0x00c40000, 0x00c4fc88)
  , payloadRelinkScript = "build-experiment-ram.sh"
  , payloadRelinkBuilder = "build-experiment-ram"
  , payloadBuildRoot = "private-data/analysis/x-m1-1.50/experiments/ram-push"
  , payloadBuildParent = RunWorkWhenSet
  , payloadRelinkInputs =
      [ ("EXPERIMENT", "experiments" </> name)
      , ("STOCK_ID4", "private-data/analysis/x-m1-1.50/lz/id4-0061c400.bin")
      , ("STOCK_ID5", "private-data/analysis/x-m1-1.50/lz/id5-00bf1a00.bin")
      , ("STOCK_PLAIN", "private-data/analysis/x-m1-1.50/lz/plain-01100000.bin")
      ]
  , payloadBankVariant = Nothing
  }

-- | Admits the bounded playback entry replacements for host emulation.
emulatorExperimentPayload :: String -> Payload
emulatorExperimentPayload name =
  let payload = experimentPayload name
  in payload { payloadRelinkInputs = ("EXPERIMENT_ADMISSION", "emulator-only") : payloadRelinkInputs payload }

payloads :: [Payload]
payloads = [bankD3Payload, bankModal75Payload, bankLifecyclePayload, bankModalLifecyclePayload, bankModalEnginePayload, bankModalRenderFramePayload, classicChromePayload, classicChromeIconPayload, usbTogglePayload, afRingPayload, experimentPayload ""]

payloadOfSize :: Int -> Maybe Payload
payloadOfSize size = case filter ((== size) . payloadAllocationSize) payloads of
  [payload] -> Just payload
  _ -> Nothing

requirePayload :: Int -> IO Payload
requirePayload size = maybe (P.reject ("allocation size "++show size++" is no RAM-push payload's extent")) pure (payloadOfSize size)

payloadWithVariant :: Maybe Layout.BankVariant -> Int -> IO Payload
payloadWithVariant variant size = do
  payload <- requirePayload size
  case variant of
    Nothing -> do
      require (isNothing (payloadBankVariant payload)) "bank payload requires a bank variant"
      pure payload
    Just selected -> do
      require (size == fromIntegral (Layout.runtimeAllocationSizeFor selected)) "bank variant and allocation size disagree"
      pure payload
        { payloadBankVariant = Just selected
        , payloadActivationCount = Layout.publicationActivationCountFor selected
        }

payloadWithPublications :: Maybe Layout.BankVariant -> Address -> Int -> [Publication] -> IO Payload
payloadWithPublications variant base size publications = do
  payload <- payloadWithVariant variant size
  if payloadKind payload /= Experiment then pure payload else
    case publications of
      [publication] | task1PumpCallPublication base publication ->
        pure payload
          { payloadAbiVersion = CallLayout.experimentTask1PumpCallAbiVersion
          , payloadSetupCount = 0
          , payloadActivationCount = 1
          }
      _ -> do
        let count = length publications
            hooks = count `div` 2
        require (even count && count * 16 <= size - 0x5000) "experiment publication vector exceeds its installer allocation"
        require (map publicationPhase publications == replicate hooks Setup ++ replicate hooks Activation)
          "experiment publications must contain one setup and one activation per hook"
        pure payload { payloadSetupCount = hooks, payloadActivationCount = hooks }

task1PumpCallPublication :: Address -> Publication -> Bool
task1PumpCallPublication (Address base) publication =
  base .&. 7 == 0 && toInteger base + 0x8000 <= 0x04000000
    && publicationIndex publication == 0
    && publicationPhase publication == Activation
    && publicationCore publication == UnknownCore
    && publicationAddress publication == Address CallLayout.experimentTask1PumpCallSite
    && publicationOld publication == WordValue CallLayout.experimentTask1PumpCallOldWord
    && CallLayout.encodeA32Call CallLayout.experimentTask1PumpCallSite base
      == Right (unWordValue (publicationNew publication))

payloadForManifest :: RamPushManifest -> IO Payload
payloadForManifest manifest =
  payloadWithPublications (manifestBankVariant manifest) (allocationBase manifest)
    (allocationSize manifest) (manifestPublications manifest)

parsePayloadPublications :: Payload -> Value -> IO [Publication]
parsePayloadPublications payload value = do
  let fixed = payloadPublicationCount payload
      (lower, upper) = if payloadKind payload == Experiment
        then (0, (payloadAllocationSize payload - 0x5000) `div` 16)
        else (fixed, fixed)
  records <- array value lower upper
  mapM (parsePublication (length records)) records

parseManifestVariant :: Value -> Int -> IO (Maybe Layout.BankVariant)
parseManifestVariant value size = do
  payload <- requirePayload size
  case payloadBankVariant payload of
    Nothing -> do
      require (field value "bank_variant" == Null) "bank_variant requires a bank payload"
      pure Nothing
    Just _ -> do
      tag <- case field value "bank_variant" of
        Null -> pure Nothing
        String identity -> pure (Just (T.unpack identity))
        _ -> P.reject "bank_variant requires a string identity"
      count <- case field value "publications" of
        Array items -> pure (V.length items)
        _ -> P.reject "publications array required"
      Just <$> either P.reject pure (Layout.bankVariantFromIdentity tag count)

unreviewedBankRefusal :: PayloadKind -> Maybe String
unreviewedBankRefusal kind = case kind of
  RecipeBankModal75 -> Just "scoped modal-75 payload has no approved live reviewed contract; use the host-only --ram-push-modal-scoped --unreviewed-relink emulator path"
  RecipeBankLifecycle -> Just "lifecycle payload has no approved live reviewed contract; use the host-only --ram-push-lifecycle --unreviewed-relink emulator path"
  RecipeBankModalLifecycle -> Just "modal lifecycle payload has no approved live reviewed contract; use the host-only --ram-push-lifecycle --ram-push-modal-scoped --unreviewed-relink emulator path"
  RecipeBankModal75MenuEngine -> Just "menu engine payload has no approved live reviewed contract; use the host-only --ram-push-modal-scoped --menu-engine-owned --unreviewed-relink emulator path"
  _ -> Nothing

requireLivePayload :: Int -> IO Payload
requireLivePayload size = do
  payload <- requirePayload size
  maybe (pure ()) P.reject (unreviewedBankRefusal (payloadKind payload))
  pure payload

payloadPublicationCount :: Payload -> Int
payloadPublicationCount payload = payloadSetupCount payload + payloadActivationCount payload

-- | Entry offsets for each payload's count-specialized installer.
payloadEntries :: Payload -> Address -> RamPushEntries
payloadEntries payload (Address base) =
  let installer = payloadInstallerStart payload base
      install = installer + 0x600
      (rollbackOffset, statusOffset) = case payloadKind payload of
        AfRing -> (0x234, 0x260)
        UsbToggle -> (0x23c, 0x268)
        _ -> (0x238, 0x264)
  in if task1PumpCallPayload payload
    then let (start, rollback, status) = CallLayout.experimentTask1PumpEntries installer
         in RamPushEntries (Address start) (Address rollback) (Address status)
    else RamPushEntries (Address install) (Address (install+rollbackOffset)) (Address (install+statusOffset))

task1PumpCallPayload :: Payload -> Bool
task1PumpCallPayload payload = payloadKind payload == Experiment
  && payloadAbiVersion payload == CallLayout.experimentTask1PumpCallAbiVersion

configGateIndex, mailboxBytes, reviewedAllocationSize :: Int
configGateIndex = 0xf7
mailboxBytes = 104
reviewedAllocationSize = 0x1dc98

installerAbiVersion :: Word32
installerAbiVersion = 5

-- | Bank, relocated compiled recipes and Classic Chrome publications.
publicationCount, setupCount, activationCount :: Int
publicationCount = 223
setupCount = 131
activationCount = 92

rendezvousSpinBound :: Word32
rendezvousSpinBound = 0x80000

consumedAllocationTag :: B.ByteString
consumedAllocationTag = C.pack "RPFREED\0"

word32le :: Word32 -> [Word8]
word32le value = [fromIntegral (value `shiftR` shift) | shift <- [0,8,16,24]]

fromWord32le :: [Word8] -> Word32
fromWord32le bytes = sum [fromIntegral byte * 256^index | (index,byte) <- zip [0..3::Int] (take 4 bytes)]

branchLinkEq :: Word32 -> Word32 -> Word32
branchLinkEq site target = 0x0b000000 .|. (((target - site - 8) `shiftR` 2) .&. 0x00ffffff)

branchLink :: Word32 -> Word32 -> Word32
branchLink site target = 0xeb000000 .|. (((target - site - 8) `shiftR` 2) .&. 0x00ffffff)

bootstrapBytes :: B.ByteString
bootstrapBytes = B.pack (concatMap word32le
  [ 0xe92d4032, 0xe1a05001, 0xee124e10, 0xe3140a01
  , branchLinkEq 0x01469b30 0x0089cda4, 0xe8850011, 0xe3a00002, 0xe8bd8032 ])


peerPrepareBytes :: B.ByteString
peerPrepareBytes = B.pack (concatMap word32le
  [ 0xe92d4010, 0xe1a04001, 0xe5922000, 0xe5911000
  , branchLink 0x01469b30 0x006b0c3c, 0xe5840000, 0xe3800002, 0xe8bd8010 ])
freeBootstrapBytes :: B.ByteString
freeBootstrapBytes = B.pack (concatMap word32le
  [ 0xe92d4070, 0xee124e10, 0xe304c003, 0xe154000c
  , branchLinkEq 0x01469b30 0x0089cdc4, 0x03a00002, 0x13a00002, 0xe8bd8070 ])

require :: Bool -> String -> IO ()
require yes message = unless yes (P.reject message)

field :: Value -> String -> Value
field (Object object) key = maybe Null id (M.lookup (K.fromString key) object)
field _ _ = Null

closed :: Value -> [String] -> IO ()
closed (Object object) keys = require (sort (map K.toString (M.keys object)) == sort keys) "closed RAM-push document keys required"
closed _ _ = P.reject "RAM-push JSON object required"

variantDocumentKeys :: Value -> [String] -> [String]
variantDocumentKeys (Object object) keys = keys ++ ["bank_variant" | M.member "bank_variant" object]
variantDocumentKeys _ keys = keys

integer :: Value -> Int -> Int -> IO Int
integer (Number n) low high = case toBoundedInteger n of
  Just value | value >= low && value <= high -> pure value
  _ -> P.reject "bounded exact RAM-push integer required"
integer _ _ _ = P.reject "bounded exact RAM-push integer required"

text :: Value -> Int -> IO String
text (String value) cap = do
  let string = T.unpack value
  require (not (null string) && length string <= cap && all (>= ' ') string) "bounded RAM-push text required"
  pure string
text _ _ = P.reject "RAM-push text required"

array :: Value -> Int -> Int -> IO [Value]
array (Array values) low high = do
  require (V.length values >= low && V.length values <= high) "bounded RAM-push list required"
  pure (V.toList values)
array _ _ _ = P.reject "RAM-push list required"

hex32 :: Value -> IO Word32
hex32 value = do
  encoded <- text value 10
  require (length encoded == 10 && take 2 encoded == "0x" && all (`elem` ("0123456789abcdef" :: String)) (drop 2 encoded)) "eight-digit lowercase hex word required"
  pure (foldl (\acc digit -> acc*16 + fromIntegral (digitToInt digit)) 0 (drop 2 encoded))

phaseValue :: Value -> IO PublicationPhase
phaseValue (String "setup") = pure Setup
phaseValue (String "activation") = pure Activation
phaseValue _ = P.reject "publication phase must be setup or activation"

coreValue :: Value -> IO CoreScope
coreValue (String "cpu0") = pure Cpu0
coreValue (String "cpu1") = pure Cpu1
coreValue (String "both") = pure Both
coreValue (String "unknown") = pure UnknownCore
coreValue _ = P.reject "publication core must be cpu0, cpu1, both or unknown"

parseEntries :: Value -> IO RamPushEntries
parseEntries value = do
  closed value ["install","rollback","status"]
  RamPushEntries <$> (Address <$> hex32 (field value "install"))
                 <*> (Address <$> hex32 (field value "rollback"))
                 <*> (Address <$> hex32 (field value "status"))

parsePublication :: Int -> Value -> IO Publication
parsePublication count value = do
  closed value ["address","core","index","new","old","phase"]
  Publication <$> integer (field value "index") 0 (count-1)
              <*> phaseValue (field value "phase")
              <*> (Address <$> hex32 (field value "address"))
              <*> (WordValue <$> hex32 (field value "old"))
              <*> (WordValue <$> hex32 (field value "new"))
              <*> coreValue (field value "core")

validateManifest :: RamPushManifest -> IO RamPushManifest
validateManifest manifest = do
  let Address base = allocationBase manifest
      size = allocationSize manifest
      end = toInteger base + toInteger size
      publications = manifestPublications manifest
      entries = manifestEntries manifest
      addresses = map (unAddress . publicationAddress) publications
      entryAddresses = map unAddress [installEntry entries,rollbackEntry entries,statusEntry entries]
  require (B.length (runtimeBytes manifest) == size) "runtime.bin length differs from manifest size"
  require (sha256 (runtimeBytes manifest) == runtimeDigest manifest) "runtime.bin SHA256 differs from manifest"
  extension <- either P.reject pure (manifestPropertyCounts manifest)
  (count, setups, activations) <- case extension of
    Nothing -> do
      payload <- payloadForManifest manifest
      pure (payloadPublicationCount payload, payloadSetupCount payload, payloadActivationCount payload)
    Just (_, counts) -> pure (Layout.publicationActualCount counts, Layout.publicationActualSetupCount counts,
      Layout.publicationActualActivationCount counts)
  require (base .&. 7 == 0 && end <= 0x100000000) "manifest allocation range is invalid"
  require (length publications == count && sort (map publicationIndex publications) == [0..count-1]) ("manifest publication indexes must be a permutation of 0.."++show (count-1))
  require (map publicationPhase publications == replicate setups Setup ++ replicate activations Activation) ("manifest publication phases must be "++show setups++" setup then "++show activations++" activation")
  require (length addresses == length (unique addresses) && all (\address -> address .&. 3 == 0) addresses) "manifest publication addresses must be distinct aligned words"
  require (all (\address -> toInteger base <= toInteger address && toInteger address + 4 <= end) entryAddresses) "manifest entries must lie inside runtime.bin"
  require (all (\address -> address .&. 3 == 0) entryAddresses && length (unique entryAddresses) == 3) "manifest entries must be distinct aligned words"
  require (all (\address -> not (inside address base size) && address /= unAddress callbackSlotAddress && not (inside address (unAddress bootstrapAddress) 32)) addresses) "manifest publication overlaps loader-owned RAM"
  when (size == payloadAllocationSize (experimentPayload "")) $ do
    payload <- payloadForManifest manifest
    let installer = payloadInstallerStart payload base
    require (if task1PumpCallPayload payload
      then entries == payloadEntries payload (Address base)
      else unAddress (installEntry entries) == installer + 0x600 && all (>= installer) entryAddresses)
      "experiment entries differ from its linked installer window"
  pure manifest
  where
    inside :: Word32 -> Word32 -> Int -> Bool
    unique = foldr (\x xs -> if x `elem` xs then xs else x:xs) []
    inside value start bytes = toInteger start <= toInteger value && toInteger value < toInteger start + toInteger bytes

parseRamPushManifest :: FilePath -> B.ByteString -> B.ByteString -> IO RamPushManifest
parseRamPushManifest path document runtime = do
  value <- either P.reject pure (decodeStrictIntegers document)
  case value of
    Object object | M.member "property_extension" object -> parsePropertyManifest path document runtime value
    _ -> parseOrdinaryManifest path document runtime value

parseOrdinaryManifest :: FilePath -> B.ByteString -> B.ByteString -> Value -> IO RamPushManifest
parseOrdinaryManifest path document runtime value = do
  closed value (variantDocumentKeys value (["base","entry","publications","runtime_sha256","schema","size","source_identity"]
    ++ ["experiment_layout" | field value "experiment_layout" /= Null]))
  _ <- integer (field value "schema") 1 1
  Address base <- Address <$> hex32 (field value "base")
  size <- integer (field value "size") (minimum (map payloadAllocationSize payloads)) (maximum (map payloadAllocationSize payloads))
  variant <- parseManifestVariant value size
  payload <- payloadWithVariant variant size
  digest <- text (field value "runtime_sha256") 64
  require (hexDigest digest) "runtime_sha256 must be lowercase SHA256"
  identity <- parseSourceIdentity (field value "source_identity")
  entries <- parseEntries (field value "entry")
  publications <- parsePayloadPublications payload (field value "publications")
  boundPayload <- payloadWithPublications variant (Address base) size publications
  symbols <- validateExperimentLayout boundPayload base runtime entries publications (field value "experiment_layout")
  validateManifest (RamPushManifest path (takeDirectory path </> "runtime.bin") (sha256 document) identity (Address base) size digest runtime entries publications variant symbols)

validateExperimentLayout :: Payload -> Word32 -> B.ByteString -> RamPushEntries -> [Publication] -> Value -> IO (Maybe Task1Symbols)
validateExperimentLayout payload _ _ _ _ Null = do
  require (not (task1PumpCallPayload payload))
    "Task1 pump call manifest requires its exact experiment_layout identity"
  pure Nothing
validateExperimentLayout payload base runtime entries publications layout = do
  require (payloadKind payload == Experiment) "experiment_layout requires an experiment payload"
  let task1Call = task1PumpCallPayload payload
  closed layout (["table_offset", "installer_end_offset"] ++ if task1Call then ["identity", "task1_symbols"] else [])
  table <- hex32 (field layout "table_offset")
  end <- hex32 (field layout "installer_end_offset")
  let records = B.pack (concatMap (concatMap word32le . wordsOf) publications)
      tableEnd = toInteger table + toInteger (B.length records)
      installer = payloadInstallerStart payload base
      alignmentMask = if task1Call then 7 else 3
  require (toInteger base + toInteger end <= 0x100000000
    && toInteger base + toInteger table >= toInteger installer
    && table .&. alignmentMask == 0 && tableEnd <= toInteger end && toInteger end <= toInteger (B.length runtime))
    "experiment publication table escapes its installer layout"
  symbols <- if task1Call then do
    identity <- text (field layout "identity") 64
    require (identity == CallLayout.experimentTask1PumpCallIdentity)
      "Task1 pump call experiment_layout identity differs"
    require (table == installer - base + CallLayout.experimentTask1PumpTableOffset
      && end == installer - base + CallLayout.experimentTask1PumpInstallerExtent)
      "Task1 pump call publication table or installer extent differs from ABI 8"
    let named = field layout "task1_symbols"
    closed named ["record", "claim"]
    record@(Address recordAt) <- Address <$> hex32 (field named "record")
    claim@(Address claimAt) <- Address <$> hex32 (field named "claim")
    let inside addr bytes = addr .&. 3 == 0 && base <= addr
          && toInteger addr + bytes <= toInteger base + 0x5000
    require (inside recordAt 212 && inside claimAt 4
      && (toInteger recordAt + 212 <= toInteger claimAt || toInteger claimAt + 4 <= toInteger recordAt))
      "linked Task1 symbols escape the code window or overlap"
    pure (Just (Task1Symbols record claim))
  else pure Nothing
  require (all (\entry -> toInteger (unAddress entry) < toInteger base + toInteger table)
    [installEntry entries, rollbackEntry entries, statusEntry entries])
    "experiment entries overlap its publication table or mutable installer state"
  require (B.take (B.length records) (B.drop (fromIntegral table) runtime) == records)
    "experiment runtime publication table differs from its manifest"
  pure symbols
  where
    wordsOf publication = [unAddress (publicationAddress publication), unWordValue (publicationOld publication),
      unWordValue (publicationNew publication), if publicationPhase publication == Setup then 0 else 1]

readFrozenTask1 :: FilePath -> IO FrozenTask1
readFrozenTask1 path = do
  document <- privateRegular "Task1 attempt freeze" path 4096
  fields <- either P.reject pure (decodeStrictIntegers document)
  closed fields ["schema", "attempt_id", "base", "manifest_sha256", "record", "claim"]
  _ <- integer (field fields "schema") 1 1
  ident <- text (field fields "attempt_id") 32
  require (length ident == 32 && all (`elem` ("0123456789abcdef" :: String)) ident
    && "4c495645" `isPrefixOf` ident && any (/= '0') (drop 8 ident))
    "Task1 attempt requires a fresh 16-byte LIVE identifier"
  digest <- text (field fields "manifest_sha256") 64
  require (hexDigest digest) "Task1 attempt manifest digest is invalid"
  base <- Address <$> hex32 (field fields "base")
  record <- Address <$> hex32 (field fields "record")
  claim <- Address <$> hex32 (field fields "claim")
  pure (FrozenTask1 (Task1AttemptId ident) base digest record claim)

verifyFrozenTask1 :: FrozenTask1 -> RamPushManifest -> IO RamPushObserver
verifyFrozenTask1 freeze manifest = do
  payload <- payloadForManifest manifest
  require (task1PumpCallPayload payload && allocationBase manifest == frozenTask1Base freeze
    && manifestDigest manifest == frozenTask1Manifest freeze
    && manifestTask1Symbols manifest == Just (Task1Symbols (frozenTask1Record freeze) (frozenTask1Claim freeze)))
    "Task1 attempt does not match its exact actual-base manifest"
  let Address base = allocationBase manifest
      record@(Address recordAt) = frozenTask1Record freeze
      claim@(Address claimAt) = frozenTask1Claim freeze
      Task1AttemptId ident = frozenTask1Id freeze
      readId (high:low:rest) = fromIntegral (16 * digitToInt high + digitToInt low) : readId rest
      readId _ = []
      empty = C.pack "DTA2" <> B.pack (word32le 1 ++ word32le 212 ++ readId ident ++ word32le 0x00723cb8)
        <> B.replicate 180 0
      inside addr n = addr .&. 3 == 0 && base <= addr && toInteger addr + n <= toInteger base + 0x5000
      slice addr n = B.take n (B.drop (fromIntegral (addr - base)) (runtimeBytes manifest))
  require (inside recordAt 212 && inside claimAt 4 && (claimAt + 4 <= recordAt || recordAt + 212 <= claimAt))
    "Task1 record or claim is out of bounds or overlaps"
  require (slice recordAt 212 == empty && slice claimAt 4 == B.replicate 4 0)
    "Task1 runtime does not contain the frozen Empty record and claim"
  pure (RequireTask1Initial (Task1Initial record claim empty))

consumeTask1Attempt :: FilePath -> FrozenTask1 -> IO ()
consumeTask1Attempt ledger freeze = do
  ensurePrivateDirectory ledger
  let Task1AttemptId ident = frozenTask1Id freeze
      sync path = bracket
        (Posix.openFd path Posix.ReadOnly Posix.defaultFileFlags {Posix.directory=True,Posix.cloexec=True})
        Posix.closeFd fileSynchronise
  writePrivateBytes (ledger </> ident) (C.pack (frozenTask1Manifest freeze ++ "\n"))
  sync ledger
  sync (takeDirectory ledger)

readRamPushManifest :: FilePath -> IO RamPushManifest
readRamPushManifest path = do
  document <- privateRegular "RAM-push manifest" path (512*1024)
  runtime <- privateRegular "RAM-push runtime" (takeDirectory path </> "runtime.bin") (512*1024)
  parseRamPushManifest path document runtime

parseSourceIdentity :: Value -> IO [(String, String)]
parseSourceIdentity (Object object) = do
  require (not (M.null object)) "source_identity must be nonempty"
  require (M.size object <= 128) "source_identity exceeds 128 entries"
  forM (M.toList object) $ \(key, item) -> do
    hash <- text item 64
    let name = K.toString key
    require (not (null name) && length name <= 256 && hexDigest hash) "source_identity entry is invalid"
    pure (name, hash)
parseSourceIdentity _ = P.reject "source_identity object required"

readRamPushPrepublication :: FilePath -> IO (RamPushManifest, B.ByteString)
readRamPushPrepublication path = do
  document <- privateRegular "RAM-push prepublication" path (512 * 1024)
  runtime <- privateRegular "RAM-push prepublication runtime" (takeDirectory path </> "runtime.bin") (512 * 1024)
  elf <- privateRegular "RAM-push prepublication ELF" (takeDirectory path </> "kernel.elf") (8 * 1024 * 1024)
  value <- either P.reject pure (decodeStrictIntegers document)
  closed value ["base", "entry", "publications", "runtime_sha256", "schema", "size", "source_identity",
    "bank_variant", "phase", "kernel_elf_sha256", "property_extension"]
  _ <- integer (field value "schema") 1 1
  phase <- text (field value "phase") 16
  require (phase == "prepublication") "RAM-push package is not preliminary linked source"
  tag <- text (field value "bank_variant") 64
  variant <- either P.reject pure (Layout.parseBankVariantTag tag)
  layout <- either P.reject pure (Layout.propertyPublicationLayout variant)
  base <- hex32 (field value "base")
  expectedSize <- either P.reject pure (Layout.propertyAllocationSize layout base)
  size <- integer (field value "size") (fromIntegral expectedSize) (fromIntegral expectedSize)
  digest <- text (field value "runtime_sha256") 64
  elfDigest <- text (field value "kernel_elf_sha256") 64
  require (hexDigest digest && digest == sha256 runtime && B.length runtime == size)
    "prepublication runtime length or digest differs"
  require (hexDigest elfDigest && elfDigest == sha256 elf) "prepublication ELF identity differs"
  let extension = field value "property_extension"
  closed extension ["capacity", "carrier_word_bound", "config_offset", "table_offset",
    "installer_extent", "engine_start", "engine_extent"]
  let exact key expected = integer (field extension key) expected expected >> pure ()
  exact "capacity" (Layout.propertyPublicationCapacity layout)
  exact "carrier_word_bound" Layout.propertyCarrierWordBound
  exact "installer_extent" (fromIntegral (Layout.propertyInstallerExtent layout))
  exact "engine_extent" (fromIntegral (Layout.propertyMenuEngineRegionExtent layout))
  configOffset <- hex32 (field extension "config_offset")
  tableOffset <- hex32 (field extension "table_offset")
  engineStart <- hex32 (field extension "engine_start")
  expectedEngine <- either P.reject pure (Layout.propertyMenuEngineRegionStart layout base)
  require (configOffset == Layout.propertyPublicationConfigOffset && tableOffset == Layout.propertyPublicationTableOffset
    && engineStart == expectedEngine) "prepublication extension placement differs"
  identity <- parseSourceIdentity (field value "source_identity")
  entries <- parseEntries (field value "entry")
  let count = Layout.publicationCountFor variant
      setups = Layout.publicationSetupCountFor variant
      entryAddresses = map unAddress [installEntry entries, rollbackEntry entries, statusEntry entries]
  publications <- array (field value "publications") count count >>= mapM (parsePublication count)
  let addresses = map (unAddress . publicationAddress) publications
      end = toInteger base + toInteger size
      distinct values = let ordered = sort values in and (zipWith (/=) ordered (drop 1 ordered))
  require (sort (map publicationIndex publications) == [0 .. count - 1]
    && map publicationPhase publications == replicate setups Setup ++ replicate (count - setups) Activation)
    "prepublication logical vector order or phase differs"
  require (distinct addresses && all (\address -> address .&. 3 == 0
    && not (toInteger base <= toInteger address && toInteger address < end)
    && address /= unAddress callbackSlotAddress
    && not (unAddress bootstrapAddress <= address && address < unAddress bootstrapAddress + 32)) addresses)
    "prepublication logical vector addresses overlap or are unaligned"
  require (distinct entryAddresses && all (\address -> address .&. 3 == 0
    && base <= address && toInteger address + 4 <= end) entryAddresses)
    "prepublication installer entries differ from the declared allocation"
  pure (RamPushManifest path (takeDirectory path </> "runtime.bin") (sha256 document) identity
    (Address base) size digest runtime entries publications (Just variant) Nothing, elf)

propertyCountsForRuntime :: Layout.BankVariant -> Word32 -> B.ByteString -> Either String (Layout.PropertyPublicationLayout, Layout.PublicationCounts)
propertyCountsForRuntime variant base runtime = do
  layout <- Layout.propertyPublicationLayout variant
  size <- Layout.propertyAllocationSize layout base
  require_ (B.length runtime == fromIntegral size) "property publication runtime size differs from the reserved layout"
  let offset = fromIntegral (Layout.runtimeInstallerBase base - base + Layout.propertyPublicationConfigOffset)
  counts <- Layout.decodePropertyPublicationConfig layout (B.take 16 (B.drop offset runtime))
  pure (layout, counts)
  where require_ condition failure = unless condition (Left failure)

manifestPropertyCounts :: RamPushManifest -> Either String (Maybe (Layout.PropertyPublicationLayout, Layout.PublicationCounts))
manifestPropertyCounts manifest = case manifestBankVariant manifest of
  Nothing -> Right Nothing
  Just variant
    | allocationSize manifest == fromIntegral (Layout.runtimeAllocationSizeFor variant) -> Right Nothing
    | otherwise -> do
        let base = unAddress (allocationBase manifest)
            runtime = runtimeBytes manifest
        (layout, counts) <- propertyCountsForRuntime variant base runtime
        let offset = fromIntegral (Layout.runtimeInstallerBase base - base + Layout.propertyPublicationTableOffset)
            table = B.take (Layout.propertyPublicationCapacity layout * 16) (B.drop offset runtime)
            records = B.pack (concatMap (concatMap word32le . wordsOf) (manifestPublications manifest))
            delta = Layout.publicationActualSetupCount counts - Layout.publicationSetupCount + 18
        checked <- Layout.validatePropertyPublicationRecords layout delta
          [if publicationPhase publication == Setup then 0 else 1 | publication <- manifestPublications manifest]
        unless (counts == checked && B.length table == Layout.propertyPublicationCapacity layout * 16
          && B.take (B.length records) table == records
          && B.all (== 0) (B.drop (B.length records) table))
          (Left "property publication table differs from its actual vector or zero reserved tail")
        pure (Just (layout, counts))
  where
    wordsOf publication = [unAddress (publicationAddress publication), unWordValue (publicationOld publication),
      unWordValue (publicationNew publication), if publicationPhase publication == Setup then 0 else 1]

parsePropertyManifest :: FilePath -> B.ByteString -> B.ByteString -> Value -> IO RamPushManifest
parsePropertyManifest path document runtime value = do
  closed value ["base", "entry", "publications", "runtime_sha256", "schema", "size", "source_identity",
    "bank_variant", "property_extension"]
  _ <- integer (field value "schema") 1 1
  base <- hex32 (field value "base")
  tag <- text (field value "bank_variant") 64
  variant <- either P.reject pure (Layout.parseBankVariantTag tag)
  (layout, counts) <- either P.reject pure (propertyCountsForRuntime variant base runtime)
  expectedSize <- either P.reject pure (Layout.propertyAllocationSize layout base)
  size <- integer (field value "size") (fromIntegral expectedSize) (fromIntegral expectedSize)
  digest <- text (field value "runtime_sha256") 64
  require (hexDigest digest && digest == sha256 runtime) "property publication runtime digest differs"
  let extension = field value "property_extension"
      delta = Layout.publicationActualSetupCount counts - Layout.publicationSetupCount + 18
  closed extension ["capacity", "carrier_word_bound", "config_offset", "table_offset",
    "installer_extent", "engine_start", "engine_extent", "delta_words", "count", "setup_count", "activation_count"]
  let exact key expected = integer (field extension key) expected expected >> pure ()
  exact "capacity" (Layout.propertyPublicationCapacity layout)
  exact "carrier_word_bound" Layout.propertyCarrierWordBound
  exact "installer_extent" (fromIntegral (Layout.propertyInstallerExtent layout))
  exact "engine_extent" (fromIntegral (Layout.propertyMenuEngineRegionExtent layout))
  exact "delta_words" delta
  exact "count" (Layout.publicationActualCount counts)
  exact "setup_count" (Layout.publicationActualSetupCount counts)
  exact "activation_count" (Layout.publicationActualActivationCount counts)
  configOffset <- hex32 (field extension "config_offset")
  tableOffset <- hex32 (field extension "table_offset")
  engineStart <- hex32 (field extension "engine_start")
  expectedEngine <- either P.reject pure (Layout.propertyMenuEngineRegionStart layout base)
  require (configOffset == Layout.propertyPublicationConfigOffset && tableOffset == Layout.propertyPublicationTableOffset
    && engineStart == expectedEngine) "property publication extension placement differs"
  identity <- parseSourceIdentity (field value "source_identity")
  entries <- parseEntries (field value "entry")
  let count = Layout.publicationActualCount counts
  publications <- array (field value "publications") count count >>= mapM (parsePublication count)
  validateManifest (RamPushManifest path (takeDirectory path </> "runtime.bin") (sha256 document) identity
    (Address base) size digest runtime entries publications (Just variant) Nothing)

hexWord :: Word32 -> String
hexWord value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

publicationValue :: Publication -> Value
publicationValue publication = Object (M.fromList
  [ ("index", Number (fromIntegral (publicationIndex publication)))
  , ("phase", String (case publicationPhase publication of Setup -> "setup"; Activation -> "activation"))
  , ("address", String (T.pack (hexWord (unAddress (publicationAddress publication)))))
  , ("old", String (T.pack (hexWord (unWordValue (publicationOld publication)))))
  , ("new", String (T.pack (hexWord (unWordValue (publicationNew publication)))))
  , ("core", String (case publicationCore publication of Cpu0 -> "cpu0"; Cpu1 -> "cpu1"; Both -> "both"; UnknownCore -> "unknown")) ])


publicationContractValue :: Publication -> Value
publicationContractValue publication = Object (M.fromList
  [ ("index", Number (fromIntegral (publicationIndex publication)))
  , ("phase", String (case publicationPhase publication of Setup -> "setup"; Activation -> "activation"))
  , ("address", String (T.pack (hexWord (unAddress (publicationAddress publication)))))
  , ("old", String (T.pack (hexWord (unWordValue (publicationOld publication)))))
  , ("core", String (case publicationCore publication of Cpu0 -> "cpu0"; Cpu1 -> "cpu1"; Both -> "both"; UnknownCore -> "unknown")) ])

publicationContractDigest :: [Publication] -> String
publicationContractDigest publications =
  sha256 (encodeCanonical (Array (V.fromList (map publicationContractValue publications))))

-- | The identity 'checkRelinkedBank' derives from the selected allowlist sources.
composedAllowlistIdentity :: String
composedAllowlistIdentity = "bank_allowlist_composed_sha256"

-- | The manifest's source identity without 'composedAllowlistIdentity'; a
-- reviewed contract pins exactly these entries.
reviewedScopeIdentity :: RamPushManifest -> [(String,String)]
reviewedScopeIdentity = filter ((/= composedAllowlistIdentity) . fst) . sourceIdentity

-- | One line per identity the manifest names unpinned, the contract pins
-- unnamed, or both carry with different digests.
sourceIdentityDifferences :: ReviewedContract -> RamPushManifest -> [String]
sourceIdentityDifferences contract manifest =
  [name ++ ": named by the manifest, not pinned" | (name,_) <- built, isNothing (lookup name pinned)]
  ++ [name ++ ": pinned, not named by the manifest" | (name,_) <- pinned, isNothing (lookup name built)]
  ++ [name ++ ": pinned " ++ expected ++ ", built " ++ actual | (name,actual) <- built, Just expected <- [lookup name pinned], expected /= actual]
  where
    built = reviewedScopeIdentity manifest
    pinned = reviewedSourceIdentity contract

validateReviewedContract :: ReviewedContract -> RamPushManifest -> IO ()
validateReviewedContract contract manifest = do
  payload <- requireLivePayload (allocationSize manifest)
  require (null (sourceIdentityDifferences contract manifest)) "manifest source identity differs from the compiled reviewed contract"
  require (publicationContractDigest (manifestPublications manifest) == reviewedPublicationContractDigest contract) "manifest publication contract differs from the compiled reviewed contract"
  require (manifestEntries manifest == payloadEntries payload (allocationBase manifest)) "manifest entry offsets differ from the compiled reviewed layout"

requireReviewedBytes :: B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> IO ()
requireReviewedBytes suppliedManifest suppliedRuntime reviewedManifest reviewedRuntime = do
  require (suppliedManifest == reviewedManifest) "supplied manifest differs byte-for-byte from the pinned builder output"
  require (suppliedRuntime == reviewedRuntime) "supplied runtime differs byte-for-byte from the pinned builder output"

requireReviewedState :: RamPushState -> RamPushManifest -> IO ()
requireReviewedState state reviewed = do
  require (stateBankVariant state == manifestBankVariant reviewed) "installed state bank variant differs from the pinned builder output"
  require (stateBase state == allocationBase reviewed && stateSize state == allocationSize reviewed) "installed state allocation differs from the pinned builder output"
  require (stateManifestDigest state == manifestDigest reviewed) "installed state manifest hash differs from the pinned builder output"
  require (stateRuntimeDigest state == runtimeDigest reviewed) "installed state runtime hash differs from the pinned builder output"
  require (stateEntries state == manifestEntries reviewed) "installed state entries differ from the pinned builder output"
  require (statePublications state == manifestPublications reviewed) "installed state publications differ from the pinned builder output"
entriesValue :: RamPushEntries -> Value
entriesValue entries = Object (M.fromList
  [ ("install", String (T.pack (hexWord (unAddress (installEntry entries)))))
  , ("rollback", String (T.pack (hexWord (unAddress (rollbackEntry entries)))))
  , ("status", String (T.pack (hexWord (unAddress (statusEntry entries))))) ])

allocStateValue :: RamAllocState -> Value
allocStateValue state = Object (M.fromList
  [ ("schema", Number 1), ("kind", String (if allocSize state == propertyAllocationBytes then "xm1-property-allocation-only-state" else "xm1-ram-alloc-state"))
  , ("base", String (T.pack (hexWord (unAddress (allocBase state)))))
  , ("size", Number (fromIntegral (allocSize state)))
  , ("cpu0", String (T.pack (hexWord (allocCpu0 state))))
  , ("table_pointer", String (T.pack (hexWord (unAddress (allocTablePointer state)))))
  , ("slot_old", String (T.pack (hexWord (unWordValue (allocSlotWord state)))))
  , ("bootstrap", String (T.pack (P.hexBytes (B.unpack (allocBootstrap state)))))
  , ("guard", String (T.pack (allocGuard state)))
  , ("product", String (T.pack (allocProduct state)))
  , ("config_f7", Number (fromIntegral (allocConfigF7 state))) ])

stateValue :: RamPushState -> Value
stateValue state = Object (M.fromList $
  [ ("schema", Number 1), ("kind", String "xm1-ram-push-state")
  , ("manifest_sha256", String (T.pack (stateManifestDigest state)))
  , ("runtime_sha256", String (T.pack (stateRuntimeDigest state)))
  , ("base", String (T.pack (hexWord (unAddress (stateBase state)))))
  , ("size", Number (fromIntegral (stateSize state)))
  , ("entry", entriesValue (stateEntries state))
  , ("publications", Array (V.fromList (map publicationValue (statePublications state))))
  , ("slot_old", String (T.pack (hexWord (unWordValue (stateSlotWord state)))))
  , ("bootstrap", String (T.pack (P.hexBytes (B.unpack (stateBootstrap state)))))
  , ("nonce", String (T.pack (hexWord (stateNonce state)))) ]
  ++ [("bank_variant", String (T.pack (Layout.bankVariantTag variant)))
     | Just variant <- [stateBankVariant state], any (`Layout.hasPublicationGroup` variant) [Layout.RenderPublication, Layout.MenuValuePublication]])

parseHexBytes :: Value -> Int -> IO B.ByteString
parseHexBytes value count = do
  encoded <- text value (2*count)
  require (length encoded == 2*count && all (`elem` ("0123456789abcdef" :: String)) encoded) "fixed lowercase hex bytes required"
  pure (B.pack [fromIntegral (16*digitToInt a + digitToInt b) | (a,b) <- pairs encoded])
  where pairs [] = []; pairs (a:b:rest) = (a,b):pairs rest; pairs _ = []

parseAllocState :: B.ByteString -> IO RamAllocState
parseAllocState document = do
  value <- either P.reject pure (decodeStrictIntegers document)
  closed value ["base","bootstrap","config_f7","cpu0","guard","kind","product","schema","size","slot_old","table_pointer"]
  _ <- integer (field value "schema") 1 1
  let propertyOnly = field value "kind" == String "xm1-property-allocation-only-state"
  require (propertyOnly || field value "kind" == String "xm1-ram-alloc-state") "RAM allocation state kind mismatch"
  base <- Address <$> hex32 (field value "base")
  size <- if propertyOnly
    then integer (field value "size") propertyAllocationBytes propertyAllocationBytes
    else do
      bytes <- integer (field value "size") (minimum (map payloadAllocationSize payloads)) (maximum (map payloadAllocationSize payloads))
      _ <- requirePayload bytes
      pure bytes
  cpu0 <- hex32 (field value "cpu0")
  table <- Address <$> hex32 (field value "table_pointer")
  slot <- WordValue <$> hex32 (field value "slot_old")
  original <- parseHexBytes (field value "bootstrap") 32
  guard <- text (field value "guard") 64
  modelName <- text (field value "product") 16
  f7 <- integer (field value "config_f7") 1 255
  require (hexDigest guard) "allocation state guard SHA256 is invalid"
  require (unAddress base /= 0 && unAddress base .&. 7 == 0) "allocation state base is invalid"
  when propertyOnly $ do
    layout <- either P.reject pure (Layout.propertyPublicationLayout Layout.modalRenderBankVariant)
    _ <- either P.reject pure (Layout.propertyAllocationSize layout (unAddress base))
    pure ()
  require (cpu0 == 0x4003 && table == callbackTableAddress && slot == callbackStockWord) "allocation state X-M1 bindings are invalid"
  require (original == bootstrapBytes && modelName == "X-M1") "allocation state session identity is invalid"
  pure (RamAllocState base size cpu0 table slot original guard modelName (fromIntegral f7))

readRamAllocState :: FilePath -> IO RamAllocState
readRamAllocState path = privateRegular "RAM allocation state" path (64*1024) >>= parseAllocState

readRetainedAllocation :: FilePath -> IO RetainedAllocation
readRetainedAllocation path = RetainedAllocation path <$> readRamAllocState path

-- | Written beside the allocation state once ram-free ends freed or uncertain.
consumedMarkerPath :: RetainedAllocation -> FilePath
consumedMarkerPath retained = retainedStatePath retained <.> "consumed"

requireUnconsumed :: RetainedAllocation -> IO ()
requireUnconsumed retained = do
  let marker = consumedMarkerPath retained
  status <- try (getSymbolicLinkStatus marker)
  case status of
    Right _ -> P.reject ("allocation state is consumed by an earlier ram-free; marker "++marker++" exists; no camera I/O sent")
    Left failure
      | isDoesNotExistError failure -> pure ()
      | otherwise -> P.reject ("consumed marker "++marker++" cannot be checked: "++displayException failure)

data FreeEnd = FreeEndFreed | FreeEndUncertain

writeConsumedMarker :: RetainedAllocation -> FreeEnd -> IO ()
writeConsumedMarker retained end = writePrivateBytes (consumedMarkerPath retained) (encodeCanonical value <> C.pack "\n")
  where
    allocation = retainedAllocation retained
    value = Object (M.fromList
      [ ("schema", Number 1), ("kind", String "xm1-ram-alloc-consumed")
      , ("base", String (T.pack (hexWord (unAddress (allocBase allocation)))))
      , ("guard", String (T.pack (allocGuard allocation)))
      , ("free_outcome", String (case end of FreeEndFreed -> "freed"; FreeEndUncertain -> "uncertain")) ])

parseState :: B.ByteString -> IO RamPushState
parseState document = do
  value <- either P.reject pure (decodeStrictIntegers document)
  closed value (variantDocumentKeys value ["base","bootstrap","entry","kind","manifest_sha256","nonce","publications","runtime_sha256","schema","size","slot_old"])
  _ <- integer (field value "schema") 1 1
  require (field value "kind" == String "xm1-ram-push-state") "RAM-unload state kind mismatch"
  manifestHash <- text (field value "manifest_sha256") 64
  runtimeHash <- text (field value "runtime_sha256") 64
  require (hexDigest manifestHash && hexDigest runtimeHash) "state SHA256 is invalid"
  base <- Address <$> hex32 (field value "base")
  size <- integer (field value "size") (minimum (map payloadAllocationSize payloads)) (maximum (map payloadAllocationSize payloads))
  variant <- parseManifestVariant value size
  payload <- payloadWithVariant variant size
  entries <- parseEntries (field value "entry")
  publications <- parsePayloadPublications payload (field value "publications")
  slot <- WordValue <$> hex32 (field value "slot_old")
  original <- parseHexBytes (field value "bootstrap") 32
  require (original == bootstrapBytes) "state bootstrap differs from the internally built allocator bootstrap"
  nonce <- hex32 (field value "nonce")
  let state = RamPushState manifestHash runtimeHash base size entries publications slot original nonce variant
      zeros = B.replicate size 0
      dummy = RamPushManifest "" "" manifestHash [] base size (sha256 zeros) zeros entries publications (payloadBankVariant payload) Nothing
  _ <- validateManifest dummy
  pure state

readRamPushState :: FilePath -> IO RamPushState
readRamPushState path = privateRegular "RAM-unload state" path (512*1024) >>= parseState

parseSizeToken :: String -> Maybe Int
parseSizeToken ('0':'x':digits) = case readHex digits of
  [(value,"")] -> Just value
  _ -> Nothing
parseSizeToken value = readMaybe value

ramAllocArguments :: [String] -> Maybe (Int,Maybe FilePath)
ramAllocArguments [size] = do
  bytes <- parseSizeToken size
  if any ((== bytes) . payloadAllocationSize) payloads then Just (bytes,Nothing) else Nothing
ramAllocArguments [size,out] | not (flag out) = do
  bytes <- parseSizeToken size
  if any ((== bytes) . payloadAllocationSize) payloads then Just (bytes,Just out) else Nothing
ramAllocArguments _ = Nothing

ramPushArguments :: [String] -> Maybe (FilePath,FilePath,Maybe FilePath)
ramPushArguments [state,manifest] | not (flag state) && not (flag manifest) = Just (state,manifest,Nothing)
ramPushArguments [state,manifest,out] | all (not . flag) [state,manifest,out] = Just (state,manifest,Just out)
ramPushArguments _ = Nothing

ramFreeArguments :: [String] -> Maybe (FilePath,Maybe FilePath)
ramFreeArguments = operationArguments
ramUnloadArguments :: [String] -> Maybe (FilePath,Maybe FilePath)
ramUnloadArguments = operationArguments
ramRelinkArguments :: [String] -> Maybe (FilePath,FilePath)
ramRelinkArguments [state,out] | not (flag state) && not (flag out) = Just (state,out)
ramRelinkArguments _ = Nothing

operationArguments :: [String] -> Maybe (FilePath,Maybe FilePath)
operationArguments [input] | not (flag input) = Just (input,Nothing)
operationArguments [input,out] | not (flag input) && not (flag out) = Just (input,Just out)
operationArguments _ = Nothing

flag :: String -> Bool
flag ('-':_) = True
flag _ = False

-- One protocol exchange of these operations, as its transfers journal at
-- their widest: packet bytes 0xff, endpoints at the descriptor maxima.
data Exchange
  = OpenExchange | IdentityExchange | CloseExchange
  | ReadExchange Int | WriteExchange Int
  | PaddedWriteExchange | PaddedReadExchange Int | PaddedQueryExchange Int | QueryExchange Int

exchangeTransfers :: Exchange -> [P.Transfer]
exchangeTransfers exchange = case exchange of
  OpenExchange -> [control, input 8]
  IdentityExchange -> request 32 128 ++ request readRequestBytes readReplyBytes
  CloseExchange -> [control, input 2]
  ReadExchange count -> request 36 (36+count)
  WriteExchange count -> request (36+count) 36
  PaddedWriteExchange -> request 0xa4 36
  PaddedReadExchange count -> request 0xa4 (36+count)
  PaddedQueryExchange replyBytes -> request 0xa4 replyBytes
  QueryExchange replyBytes -> request 32 replyBytes
  where
    control = P.controlTransfer (replicate 12 0xff)
    input = P.BulkIn 0x8f
    request out replyBytes = [control, P.BulkOut 15 (replicate out 0xff), control, input replyBytes]

chunkedExchanges :: Payload -> (Int -> [Exchange]) -> [Exchange]
chunkedExchanges payload exchanges = concat [exchanges (min 248 (size-offset)) | offset <- [0,248..size-1]]
  where size = payloadAllocationSize payload

verifiedWriteExchanges :: Int -> [Exchange]
verifiedWriteExchanges count = [WriteExchange count, ReadExchange count]

sessionExchanges :: [Exchange] -> [Exchange]
sessionExchanges body = OpenExchange : IdentityExchange : body ++ [CloseExchange]

bootstrapExchanges, retargetExchanges, outputCallExchanges :: [Exchange]
bootstrapExchanges = ReadExchange 8 : replicate 6 PaddedWriteExchange ++ replicate 3 (PaddedQueryExchange 32) ++ [ReadExchange 4]
retargetExchanges = verifiedWriteExchanges 4 ++ verifiedWriteExchanges 4 ++ [QueryExchange 32]
outputCallExchanges = retargetExchanges ++ [ReadExchange 8, ReadExchange mailboxBytes]
publicationReadExchanges :: Payload -> [Exchange]
publicationReadExchanges payload = replicate (payloadPublicationCount payload) (ReadExchange 4)

-- The note lines, the stop record and one failing transfer's outcome.
ramJournalMarginBytes :: Int
ramJournalMarginBytes = 65536

-- Each cap is the margin plus the acquisition stages plus every transfer of
-- the operation's completed path at the payload's allocation size.
ramJournalCapFor :: [Exchange] -> Int
ramJournalCapFor exchanges = ramJournalMarginBytes
  + sum (map stageJournalBytes ["init","list","open","claim"])
  + sum (map txJournalBytes (concatMap exchangeTransfers (sessionExchanges exchanges)))

ramAllocJournalCapBytes, ramPushJournalCapBytes, ramFreeJournalCapBytes, ramUnloadJournalCapBytes :: Payload -> Int
ramAllocJournalCapBytes payload = allocationJournalCapBytes (PayloadAllocation payload)

allocationJournalCapBytes :: AllocationRequest -> Int
allocationJournalCapBytes request = ramJournalCapFor $
  replicate 2 (ReadExchange 4) ++ bootstrapExchanges ++ [ReadExchange 8]
  ++ (case request of PayloadAllocation _ -> []; PropertyAllocation _ -> [ReadExchange 16])
  ++ verifiedWriteExchanges 4 ++ bootstrapExchanges ++ [ReadExchange 4]
  ++ [ReadExchange (min 248 (size-offset)) | offset <- [0,248..size-1]]
  where Heap.AllocationBytes bytes = allocationRequestBytes request
        size = fromIntegral bytes
ramPushJournalCapBytes payload = ramJournalCapFor $
  replicate 2 (ReadExchange 4) ++ publicationReadExchanges payload ++ chunkedExchanges payload (pure . ReadExchange)
  ++ chunkedExchanges payload verifiedWriteExchanges ++ retargetExchanges ++ retargetExchanges
  ++ (if task1PumpCallPayload payload then map ReadExchange [212, 4, 8] else [])
  ++ outputCallExchanges ++ publicationReadExchanges payload
ramFreeJournalCapBytes payload = ramJournalCapFor $
  replicate 2 (ReadExchange 4) ++ chunkedExchanges payload (pure . ReadExchange)
  ++ verifiedWriteExchanges (B.length consumedAllocationTag) ++ bootstrapExchanges ++ [ReadExchange 4]
ramUnloadJournalCapBytes payload = ramJournalCapFor $
  replicate 2 (ReadExchange 4) ++ publicationReadExchanges payload ++ outputCallExchanges ++ publicationReadExchanges payload ++ [ReadExchange 4]

ramFrame :: Int -> Word32 -> [Word8] -> [Word8]
ramFrame function address payload = concatMap word32le [0x200001,0,0,0,fromIntegral function,0,0,address,fromIntegral (B.length (B.pack payload))] ++ payload

readFrame :: Address -> Int -> [Word8]
readFrame (Address address) count = concatMap word32le [0x200001,0,0,0,2,0,0,address,fromIntegral count]

queryFrame :: Word32 -> [Word8]
queryFrame nonce = word32le 0x450006 ++ replicate 12 0 ++ word32le nonce ++ replicate 12 0

data Live = Live Session Candidate Int

openLive :: Session -> Held -> IO Live
openLive session held = do
  device <- acquireDevice session held
  _ <- tx session (P.controlTransfer (P.control 0xc0 8 0)) 12
  reply <- tx session (P.BulkIn (inputEndpoint (descriptors device)) 8) 8
  require (drop 2 reply == openReplyTail) "C0 reply tail mismatch"
  let sid = fromIntegral (reply!!0) + 256*fromIntegral (reply!!1)
  pure (Live session device sid)

identityAndGate :: Live -> IO (String,Word8)
identityAndGate (Live session device sid) = do
  let input = inputEndpoint (descriptors device); output = outputEndpoint (descriptors device)
  _ <- tx session (P.controlTransfer (P.control 0xd0 32 sid)) 12
  _ <- tx session (P.BulkOut output P.identityPacket) 32
  _ <- tx session (P.controlTransfer (P.control 0xd1 128 sid)) 12
  identity <- tx session (P.BulkIn input 128) 128
  model <- either P.reject pure (P.decodeProduct identity)
  require (model == "X-M1") "RAM push requires an X-M1 identity"
  _ <- tx session (P.controlTransfer (P.control 0xd0 readRequestBytes sid)) 12
  _ <- tx session (P.BulkOut output (readRequestFrame (ReadWindow 0 0 "f7"))) readRequestBytes
  _ <- tx session (P.controlTransfer (P.control 0xd1 readReplyBytes sid)) 12
  reply <- tx session (P.BulkIn input readReplyBytes) readReplyBytes
  bytes <- either P.reject pure (decodeReadReply (ReadWindow 0 0 "f7") reply)
  require (bytes !! configGateIndex /= 0) "0xf7 reads zero; RAM push refused"
  pure (model, bytes !! configGateIndex)

readMemory :: Live -> Address -> Int -> IO B.ByteString
readMemory (Live session device sid) address count = do
  require (count >= 1 && count <= 248) "RAM read length outside 1..248"
  let input = inputEndpoint (descriptors device); output = outputEndpoint (descriptors device); frame = readFrame address count; replyBytes = 36+count
  _ <- tx session (P.controlTransfer (P.control 0xd0 36 sid)) 12
  _ <- tx session (P.BulkOut output frame) 36
  _ <- tx session (P.controlTransfer (P.control 0xd1 replyBytes sid)) 12
  reply <- tx session (P.BulkIn input replyBytes) replyBytes
  require (take 4 reply == word32le 0x200001 && fromWord32le (drop 4 reply) == 0 && fromWord32le (drop 8 reply) == 0 && fromWord32le (drop 16 reply) == 2 && fromWord32le (drop 28 reply) == unAddress address && fromWord32le (drop 32 reply) == fromIntegral count) "RAM read reply mismatch"
  pure (B.pack (drop 36 reply))

writeMemory :: Live -> Address -> B.ByteString -> IO ()
writeMemory (Live session device sid) address payload = do
  let count = B.length payload
  require (count >= 1 && count <= 256) "RAM write length outside 1..256"
  let input = inputEndpoint (descriptors device); output = outputEndpoint (descriptors device); frame = ramFrame 3 (unAddress address) (B.unpack payload)
  _ <- tx session (P.controlTransfer (P.control 0xd0 (36+count) sid)) 12
  _ <- tx session (P.BulkOut output frame) (36+count)
  _ <- tx session (P.controlTransfer (P.control 0xd1 36 sid)) 12
  reply <- tx session (P.BulkIn input 36) 36
  require (take 4 reply == word32le 0x200001 && fromWord32le (drop 4 reply) == 0 && fromWord32le (drop 8 reply) == 0 && fromWord32le (drop 16 reply) == 3 && fromWord32le (drop 28 reply) == unAddress address && fromWord32le (drop 32 reply) == fromIntegral count) "RAM write reply mismatch"
writeMemoryPadded :: Live -> Address -> B.ByteString -> B.ByteString -> IO ()
writeMemoryPadded (Live session device sid) address payload window = do
  let count = B.length payload
      prefix = ramFrame 3 (unAddress address) (B.unpack payload)
      frame = prefix ++ replicate (0x84 - length prefix) 0 ++ B.unpack window
      input = inputEndpoint (descriptors device)
      output = outputEndpoint (descriptors device)
  require (count >= 1 && count <= 256 && B.length window == 32 && length frame == 0xa4) "padded RAM write shape mismatch"
  _ <- tx session (P.controlTransfer (P.control 0xd0 0xa4 sid)) 12
  _ <- tx session (P.BulkOut output frame) 0xa4
  _ <- tx session (P.controlTransfer (P.control 0xd1 36 sid)) 12
  reply <- tx session (P.BulkIn input 36) 36
  require (take 4 reply == word32le 0x200001 && fromWord32le (drop 4 reply) == 0 && fromWord32le (drop 8 reply) == 0 && fromWord32le (drop 16 reply) == 3 && fromWord32le (drop 28 reply) == unAddress address && fromWord32le (drop 32 reply) == fromIntegral count) "padded RAM write reply mismatch"

queryPadded :: Live -> Word32 -> Int -> B.ByteString -> IO B.ByteString
queryPadded (Live session device sid) tag replyBytes window = do
  let prefix = queryFrame tag
      frame = prefix ++ replicate (0x84 - length prefix) 0 ++ B.unpack window
      input = inputEndpoint (descriptors device)
      output = outputEndpoint (descriptors device)
  require (B.length window == 32 && length frame == 0xa4) "padded query shape mismatch"
  _ <- tx session (P.controlTransfer (P.control 0xd0 0xa4 sid)) 12
  _ <- tx session (P.BulkOut output frame) 0xa4
  _ <- tx session (P.controlTransfer (P.control 0xd1 replyBytes sid)) 12
  B.pack <$> tx session (P.BulkIn input replyBytes) replyBytes

withCallbackRetarget :: String -> IO () -> IO a -> IO a
withCallbackRetarget target restoreSlot action = mask $ \restore -> do
  result <- try (restore action)
  restored <- try restoreSlot
  case (result,restored) of
    (Right value,Right ()) -> pure value
    (Left (failure::SomeException),Right ()) ->
      P.reject ("callback transaction failed after retarget; stock callback slot restored: "++displayException failure)
    (Right _,Left (failure::SomeException)) ->
      P.reject ("callback slot may still point at "++target++"; do not use camera; power it off now: "++displayException failure)
    (Left (failure::SomeException),Left (restoreFailure::SomeException)) ->
      P.reject ("callback slot may still point at "++target++"; do not use camera; power it off now: "
                ++displayException failure++"; restore failed: "++displayException restoreFailure)

bootstrapCall :: Live -> B.ByteString -> Word32 -> IO B.ByteString
bootstrapCall live window tag = withBootstrapRetarget live window (\retarget -> bootstrapQuery retarget tag)

-- | The callback slot retargeted to the request-buffer bootstrap for the
-- frames `action` sends. Every frame from the bounded-descriptor write to
-- the verified slot restore is a 164-byte frame carrying `window`.
data BootstrapRetarget = BootstrapRetarget
  { bootstrapQuery :: Word32 -> IO B.ByteString
  -- | The 8-byte output descriptor, read by a 164-byte function 2 frame.
  , bootstrapOutputRead :: IO B.ByteString
  -- | Writes back the output descriptor read before the retarget.
  , bootstrapOutputRestore :: IO ()
  -- | The same calls with every transfer ending by the given session-clock
  -- time; one that would end later is refused or fails as a deadline stop.
  , bootstrapBy :: Word64 -> BootstrapRetarget
  }

withBootstrapRetarget :: Live -> B.ByteString -> (BootstrapRetarget -> IO a) -> IO a
withBootstrapRetarget live window action = do
  savedOutput <- readMemory live queryOutputAddress 8
  let boundedOutput = B.pack (word32le (unAddress bootstrapAddress) ++ word32le 32)
      restoreOutput = writeMemoryPadded live queryOutputAddress savedOutput window
      restoreSlot = do
        writeMemoryPadded live callbackSlotAddress (B.pack (word32le (unWordValue callbackStockWord))) window
        restored <- wordAt <$> readMemory live callbackSlotAddress 4
        require (restored == unWordValue callbackStockWord) "callback slot restore after bootstrap mismatch"
      calls through = BootstrapRetarget
        { bootstrapQuery = \tag -> queryPadded through tag 32 window
        , bootstrapOutputRead = readMemoryPadded through queryOutputAddress 8 window
        , bootstrapOutputRestore = writeMemoryPadded through queryOutputAddress savedOutput window
        , bootstrapBy = \deadline -> calls (liveBy deadline through) }
  writeMemoryPadded live queryOutputAddress boundedOutput window
  withCallbackRetarget "request-buffer bootstrap bytes" restoreSlot $ do
    writeMemoryPadded live callbackSlotAddress (B.pack (word32le (unAddress cacheCleanInvalidate))) window
    _ <- queryPadded live 0 32 window
    writeMemoryPadded live callbackSlotAddress (B.pack (word32le (unAddress cacheControl))) window
    _ <- queryPadded live 0 32 window
    restoreOutput
    writeMemoryPadded live callbackSlotAddress (B.pack (word32le (unAddress bootstrapAddress))) window
    action (calls live)

liveBy :: Word64 -> Live -> Live
liveBy deadline (Live session device sid) = Live session { sessionDeadline = min deadline (sessionDeadline session) } device sid

-- | readMemory as a 164-byte frame: the function 2 request, zeros to 0x84 and
-- `window`, for reads inside a bootstrap retarget.
readMemoryPadded :: Live -> Address -> Int -> B.ByteString -> IO B.ByteString
readMemoryPadded (Live session device sid) address count window = do
  let prefix = readFrame address count
      frame = prefix ++ replicate (0x84 - length prefix) 0 ++ B.unpack window
      input = inputEndpoint (descriptors device); output = outputEndpoint (descriptors device); replyBytes = 36+count
  require (count >= 1 && count <= 248 && B.length window == 32 && length frame == 0xa4) "padded RAM read shape mismatch"
  _ <- tx session (P.controlTransfer (P.control 0xd0 0xa4 sid)) 12
  _ <- tx session (P.BulkOut output frame) 0xa4
  _ <- tx session (P.controlTransfer (P.control 0xd1 replyBytes sid)) 12
  reply <- tx session (P.BulkIn input replyBytes) replyBytes
  require (take 4 reply == word32le 0x200001 && fromWord32le (drop 4 reply) == 0 && fromWord32le (drop 8 reply) == 0 && fromWord32le (drop 16 reply) == 2 && fromWord32le (drop 28 reply) == unAddress address && fromWord32le (drop 32 reply) == fromIntegral count) "padded RAM read reply mismatch"
  pure (B.pack (drop 36 reply))

requireGenericCallbackReply :: B.ByteString -> IO ()
requireGenericCallbackReply reply =
  require (B.take 8 (B.drop 4 reply) == B.pack (word32le 1 ++ word32le 0xffff)) "generic callback reply mismatch"

writeVerified :: Live -> Address -> B.ByteString -> IO ()
writeVerified live address bytes = do
  writeMemory live address bytes
  readback <- readMemory live address (B.length bytes)
  require (readback == bytes) "RAM write readback mismatch"

writeWordVerified :: Live -> Address -> Word32 -> IO ()
writeWordVerified live address value = writeVerified live address (B.pack (word32le value))

queryGeneric :: Live -> Word32 -> Int -> IO B.ByteString
queryGeneric (Live session device sid) tag replyBytes = do
  let input = inputEndpoint (descriptors device); output = outputEndpoint (descriptors device); frame = queryFrame tag
  _ <- tx session (P.controlTransfer (P.control 0xd0 32 sid)) 12
  _ <- tx session (P.BulkOut output frame) 32
  _ <- tx session (P.controlTransfer (P.control 0xd1 replyBytes sid)) 12
  B.pack <$> tx session (P.BulkIn input replyBytes) replyBytes

retargetCall :: Live -> Word32 -> Word32 -> Int -> IO B.ByteString
retargetCall live target tag replyBytes =
  withCallbackRetarget "stock cache-helper bytes"
    (writeWordVerified live callbackSlotAddress (unWordValue callbackStockWord)) $ do
      writeWordVerified live callbackSlotAddress target
      queryGeneric live tag replyBytes

-- | The stock 0x450006 reply is a 32-byte header naming the output length;
-- the mailbox itself is read from the callback's output descriptor.
retargetOutputCall :: Live -> Address -> Int -> Word32 -> Word32 -> IO B.ByteString
retargetOutputCall live allocationBase allocationLength target tag = do
  reply <- withCallbackRetarget "uploaded runtime bytes"
    (writeWordVerified live callbackSlotAddress (unWordValue callbackStockWord)) $ do
      writeWordVerified live callbackSlotAddress target
      queryGeneric live tag 32
  require (B.length reply == 32 && wordAt reply == 0x00450006 && wordAt (B.drop 20 reply) == fromIntegral mailboxBytes) "output callback reply header mismatch"
  descriptor <- readMemory live queryOutputAddress 8
  let outputAddress = wordAt descriptor
      outputLength = fromIntegral (wordAt (B.drop 4 descriptor))
      allocationStart = toInteger (unAddress allocationBase)
      allocationEnd = allocationStart + toInteger allocationLength
      outputStart = toInteger outputAddress
      outputEnd = outputStart + toInteger outputLength
  require (outputLength == mailboxBytes && outputAddress .&. 3 == 0 &&
           outputStart >= allocationStart && outputEnd <= allocationEnd) "output callback mailbox descriptor is invalid"
  readMemory live (Address outputAddress) mailboxBytes

synchronizeUploaded :: Live -> IO ()
synchronizeUploaded live = do
  _ <- retargetCall live (unAddress cacheCleanInvalidate) 0 32
  _ <- retargetCall live (unAddress cacheControl) 0 32
  pure ()

wordAt :: B.ByteString -> Word32
wordAt = fromWord32le . B.unpack

preflightSlot :: Live -> IO WordValue
preflightSlot live = do
  tablePointer <- wordAt <$> readMemory live callbackTablePointerAddress 4
  require (tablePointer == unAddress callbackTableAddress) "query callback table pointer mismatch"
  slot <- wordAt <$> readMemory live callbackSlotAddress 4
  require (slot == unWordValue callbackStockWord) "query callback slot mismatch"
  pure (WordValue slot)

preflight :: Live -> [Publication] -> IO WordValue
preflight live publications = do
  slot <- preflightSlot live
  forM_ publications $ \publication -> do
    current <- wordAt <$> readMemory live (publicationAddress publication) 4
    require (current == unWordValue (publicationOld publication)) ("publication old-word mismatch at "++hexWord (unAddress (publicationAddress publication)))
  pure slot

allocationDigest :: Live -> Address -> Int -> IO String
allocationDigest live base size = do
  chunks <- forM [0,248..size-1] $ \offset -> do
    let count = min 248 (size-offset)
    readMemory live (Address (unAddress base + fromIntegral offset)) count
  pure (sha256 (B.concat chunks))

uploadRuntime :: Live -> RamPushManifest -> IO ()
uploadRuntime live manifest = forM_ [0,248..allocationSize manifest-1] $ \offset -> do
  let chunk = B.take 248 (B.drop offset (runtimeBytes manifest))
      address = Address (unAddress (allocationBase manifest) + fromIntegral offset)
  writeVerified live address chunk

nonceFor :: RamPushManifest -> Word32
nonceFor manifest = fromWord32le (take 4 (B.unpack (C.pack (manifestDigest manifest)))) .&. 0x00ffffff

mailboxStatus :: Payload -> B.ByteString -> Word32 -> Word32 -> IO Bool
mailboxStatus payload mailbox nonce operation = do
  require (B.length mailbox == mailboxBytes) "installer mailbox length mismatch"
  let word offset = fromWord32le (drop offset (B.unpack mailbox))
      count = fromIntegral (payloadPublicationCount payload)
  require (word 0 == 0x31504d52 && word 4 == payloadAbiVersion payload && word 8 == nonce && word 12 == operation) "installer mailbox identity mismatch"
  if word 16 == 0xfffffff9
    then pure False
    else do
      when (word 16 == 0xfffffff8) $
        P.reject "installer completion timed out after rendezvous; publication state is uncertain; do not use camera; power it off now"
      require (word 16 == 0 && word 20 == count) "installer refused or did not validate all publications"
      when (operation == 1) (require (word 24 == fromIntegral (payloadSetupCount payload) && word 28 == fromIntegral (payloadActivationCount payload) && word 32 == 0) "installer publication counts mismatch")
      when (operation == 2) (require (word 32 == count) "rollback restore count mismatch")
      require (word 36 == 0x4003 && word 40 == nonce && word 44 /= word 36 && word 48 == 0 && word 52 == count) "installer core or peer report mismatch"
      require (word 56 == rendezvousSpinBound && word 60 < rendezvousSpinBound && word 76 < rendezvousSpinBound) "installer rendezvous spin report mismatch"
      require (word 64 == nonce && word 68 == nonce && word 72 == nonce) "installer rendezvous report mismatch"
      pure True

writeAllocStateFile :: FilePath -> RamAllocState -> IO FilePath
writeAllocStateFile directory state = do
  let path = directory </> "ram-alloc-state.json"
  writePrivateBytes path (encodeCanonical (allocStateValue state) <> C.pack "\n")
  pure path

runRamAlloc :: Int -> Clock -> UsbApi -> FilePath -> IO RamAllocOutcome
runRamAlloc size clock api directory
  | Just reason <- payloadOfSize size >>= unreviewedBankRefusal . payloadKind = pure (RamAllocRefused reason)
  | otherwise = runRamAllocWith xm1PeerCacheAvailability size clock api directory

runRamAllocWith :: PeerCacheAvailability -> Int -> Clock -> UsbApi -> FilePath -> IO RamAllocOutcome
runRamAllocWith availability size clock api directory
  | availability == PeerCacheUnbound = pure (RamAllocRefused "X-M1 peer-core cache binding is unbound; no camera write sent")
  | otherwise = case payloadOfSize size of
      Nothing -> pure (RamAllocRefused ("allocation size must equal a payload's extent: "++unwords [hexWord (fromIntegral (payloadAllocationSize p)) | p <- payloads]))
      Just payload -> runBoundedAllocation (PayloadAllocation payload) clock api directory

propertyAllocationBytes :: Int
propertyAllocationBytes = fromIntegral (either error id $ do
  layout <- Layout.propertyPublicationLayout Layout.modalRenderBankVariant
  Layout.propertyAllocationSize layout 0)

runPropertyAllocationWith :: PeerCacheAvailability -> Layout.PropertyPublicationLayout -> Heap.ArenaLayout -> Clock -> UsbApi -> FilePath -> IO RamAllocOutcome
runPropertyAllocationWith availability layout arena clock api directory
  | availability == PeerCacheUnbound = pure (RamAllocRefused "X-M1 peer-core cache binding is unbound; no emulator write sent")
  | otherwise = case Layout.propertyAllocationSize layout 0 of
      Left reason -> pure (RamAllocRefused reason)
      Right bytes | fromIntegral bytes == propertyAllocationBytes -> runBoundedAllocation (PropertyAllocation arena) clock api directory
      Right _ -> pure (RamAllocRefused "property allocation extent differs from the bounded layout")

runBoundedAllocation :: AllocationRequest -> Clock -> UsbApi -> FilePath -> IO RamAllocOutcome
runBoundedAllocation request clock api directory = do
      let Heap.AllocationBytes requested = allocationRequestBytes request
          size = fromIntegral requested
          chunks = (size+247) `div` 248
          cap = allocationJournalCapBytes request
          deadline = transferTimeoutMs*(200 + 4*chunks)
      session <- newSession clock api directory cap deadline
      held <- newHeld
      active <- newIORef False
      opened <- newIORef Nothing
      result <- try $ mask $ \restore -> restore $ do
        live <- openLive session held
        writeIORef opened (Just live)
        (modelName,f7) <- identityAndGate live
        slot <- preflightSlot live
        writeIORef active True
        allocationReply <- bootstrapCall live bootstrapBytes (fromIntegral size)
        requireGenericCallbackReply allocationReply
        output <- readMemory live queryOutputAddress 8
        let base = wordAt output; core = fromWord32le (drop 4 (B.unpack output))
        require (core == 0x4003 && base /= 0 && base .&. 7 == 0) "allocator bootstrap returned an invalid base or CPU0 identity"
        require (toInteger base + toInteger size <= toInteger (maxBound :: Word32)) "allocator bootstrap extent overflows the address domain"
        case request of
          PayloadAllocation _ -> pure ()
          PropertyAllocation arena -> do
            bound <- either (P.reject . show) pure (Heap.boundOwnedAllocation arena (Heap.HeapAddress base) (Heap.AllocationBytes requested))
            let Heap.HeapAddress headerAddress = Heap.allocationHeaderAddress bound
            header <- readMemory live (Address headerAddress) 16
            _ <- either (P.reject . show) pure (Heap.admitOwnedAllocation bound header)
            note session "owned-heap-header" ("prefix="++hexWord headerAddress++";bytes="++show (B.unpack header))
        note session "allocation-owned" ("base="++hexWord base++";size="++show size)
        writeWordVerified live (Address (unAddress queryOutputAddress + 4)) (fromIntegral size)
        peerReply <- bootstrapCall live peerPrepareBytes 6
        requireGenericCallbackReply peerReply
        peerStatus <- wordAt <$> readMemory live queryOutputAddress 4
        require (peerStatus == 0) "logical-core-1 pre-upload range maintenance failed"
        guard <- allocationDigest live (Address base) size
        path <- writeAllocStateFile directory (RamAllocState (Address base) size core callbackTableAddress slot bootstrapBytes guard modelName f7)
        note session "ram-alloc-complete" ("state="++path)
        writeIORef active False
        pure path
      isActive <- readIORef active
      liveForCleanup <- if isActive then pure Nothing else readIORef opened
      cleanupFailures <- cleanupHost session held liveForCleanup
      case (result,cleanupFailures) of
        (_, failure:_) -> pure (RamAllocUncertain ("cleanup uncertain: "++failure))
        (Right path,[]) -> pure (RamAllocated path)
        (Left (failure::SomeException),[]) -> do
          let message = displayException failure
          _ <- try (recordWithin cap directory "ram-alloc-stop" (message++";allocation-active="++show isActive)) :: IO (Either SomeException ())
          pure (if isActive then RamAllocUncertain message else RamAllocRefused message)

writeStateFile :: FilePath -> RamPushState -> IO FilePath
writeStateFile directory state = do
  let path = directory </> "ram-push-state.json"
  writePrivateBytes path (encodeCanonical (stateValue state) <> C.pack "\n")
  pure path

-- | Workspace root: BUILD_WORKSPACE_DIRECTORY under `bazel run`, else the
-- current directory.
reviewedWorkspace :: IO FilePath
reviewedWorkspace = lookupEnv "BUILD_WORKSPACE_DIRECTORY" >>= maybe getCurrentDirectory pure

-- | Passes the workspace root and the build directory relative to it. The
-- directory is removed when the action returns.
withReviewedBuildDirectory :: Payload -> (FilePath -> FilePath -> IO a) -> IO a
withReviewedBuildDirectory payload action = do
  root <- reviewedWorkspace >>= makeAbsolute
  bracket (create root) (removeDirectoryRecursive . (root </>)) (action root)
  where
    create root = do
      parent <- case payloadBuildParent payload of
        RunWorkWhenSet -> maybe (root </> payloadBuildRoot payload) id <$> lookupEnv "XM1_RUN_WORK"
        BuildRootOnly -> pure (root </> payloadBuildRoot payload)
      createDirectoryIfMissing True parent
      (path,temporaryHandle) <- openTempFile parent ".transport-auth-"
      hClose temporaryHandle
      removeFile path
      createDirectory path
      setFileMode path 0o700
      pure (makeRelative root path)

-- | The relink script, builder and toolchain a pinned build runs, the
-- payload they build and, for the bank, its Rust inputs.
data RamPushRelinker = RamPushRelinker
  { relinkerScript :: FilePath
  , relinkerBuilder :: FilePath
  , relinkerToolchain :: RamPushToolchain
  , relinkerPayload :: Payload
  , relinkerRust :: Maybe RustBankInputs
  }

-- | The bank's compiled Rust archive and the cross-toolchain's build facts.
data RustBankInputs = RustBankInputs
  { rustBankArchive :: FilePath
  , rustBankBuildFacts :: FilePath
  }

-- | From the running executable's runfiles, which `//transport:camera-core`
-- populates in every binary linking it.
runfilesRelinker :: Payload -> IO RamPushRelinker
runfilesRelinker payload = do
  executable <- getExecutablePath
  let firmware = (executable ++ ".runfiles") </> "_main" </> "host" </> "firmware"
  rust <- case payloadKind payload of
    RecipeBankD3 -> Just <$> (RustBankInputs <$> rustServiceObject RecipeBankD3 <*> rustServiceFacts)
    RecipeBankModal75 -> Just <$> (RustBankInputs <$> rustServiceObject RecipeBankModal75 <*> rustServiceFacts)
    RecipeBankLifecycle -> Just <$> (RustBankInputs <$> rustServiceObject RecipeBankLifecycle <*> rustServiceFacts)
    RecipeBankModalLifecycle -> Just <$> (RustBankInputs <$> rustServiceObject RecipeBankModalLifecycle <*> rustServiceFacts)
    RecipeBankModal75MenuEngine -> Just <$> (RustBankInputs <$> rustServiceObject RecipeBankModal75MenuEngine <*> rustServiceFacts)
    _ -> pure Nothing
  let relinker = RamPushRelinker (firmware </> payloadRelinkScript payload) (firmware </> payloadRelinkBuilder payload) ramPushToolchain payload rust
  forM_ [relinkerScript relinker, relinkerBuilder relinker] $ \path -> do
    present <- doesFileExist path
    require present ("RAM-push relinker is missing from this binary's runfiles: "++path)
  pure relinker

-- | The bank's compiled Rust service object, from this binary's runfiles.
rustServiceObject :: PayloadKind -> IO FilePath
rustServiceObject kind = do
  executable <- getExecutablePath
  let archive = case kind of
        RecipeBankModal75 -> "bank-modal.a"
        RecipeBankLifecycle -> "bank-lifecycle.a"
        RecipeBankModalLifecycle -> "bank-modal-lifecycle.a"
        RecipeBankModal75MenuEngine -> "bank-modal.a"
        _ -> "bank.a"
      path = (executable ++ ".runfiles") </> "_main" </> "replacement" </> "bank" </> archive
  present <- doesFileExist path
  require present ("the bank's Rust service object is missing from this binary's runfiles: " ++ path)
  pure path

-- | The pinned cross-toolchain's build facts, from this binary's runfiles.
rustServiceFacts :: IO FilePath
rustServiceFacts = do
  executable <- getExecutablePath
  let path = (executable ++ ".runfiles") </> "_main" </> "replacement" </> "bank" </> "build-facts.txt"
  present <- doesFileExist path
  require present ("the Rust cross-toolchain's build facts are missing from this binary's runfiles: " ++ path)
  pure path

-- | A pinned build's outputs; `pinnedDirectory` is removed when the action returns.
data PinnedBuild = PinnedBuild
  { pinnedManifest :: RamPushManifest
  , pinnedDocument :: B.ByteString
  , pinnedRuntime :: B.ByteString
  , pinnedDirectory :: FilePath
  , pinnedAllowlist :: AllowlistOutcome
  }

-- | Whether a build whose bank ELF fails the allowlist is still returned.
data AllowlistPolicy = EnforceAllowlist | OverrideAllowlist OverrideReason deriving (Eq, Show)

-- | Why a failing bank build was let through.
newtype OverrideReason = OverrideReason String deriving (Eq, Show)

-- | NoBankCode: the payload links no recipe-bank object, so no bank ELF is checked.
data AllowlistOutcome = AllowlistPassed Report | AllowlistOverridden OverrideReason Report | NoBankCode

-- | The outcome as a receipt object: the check's report, with an overridden
-- result carrying its reason.
allowlistReceipt :: AllowlistOutcome -> Value
allowlistReceipt (AllowlistPassed report) = reportValue report
allowlistReceipt (AllowlistOverridden (OverrideReason reason) report) = case reportValue report of
  Object object -> Object (M.insert "result" (String "overridden") (M.insert "override_reason" (String (T.pack reason)) object))
  other -> other
allowlistReceipt NoBankCode = Object (M.fromList [("result", String "not-applicable"), ("reason", String "the payload links no recipe-bank object")])

-- | Checks kernel.elf against the selected source-bound allowlist composition.
checkRelinkedBank :: Layout.BankVariant -> AllowlistPolicy -> FilePath -> FilePath -> RamPushManifest -> IO AllowlistOutcome
checkRelinkedBank variant policy root output manifest = do
  sources <- forM (bankAllowlistSourcePaths variant) $ \path -> do
    bytes <- B.readFile (root </> path)
    require (B.length bytes <= 1024*1024) "bank allowlist source exceeds its size bound"
    require (lookup path (sourceIdentity manifest) == Just (sha256 bytes)) "bank allowlist differs from the manifest's source identity"
    pure (path, bytes)
  expected <- either (P.reject . ("bank allowlist composition failed before USB: " ++)) pure (composeBankAllowlist variant sources)
  allowlist <- B.readFile (output </> "bank-allowlist-input.json")
  require (allowlist == expected) "bank allowlist output differs from the selected source composition"
  require (lookup composedAllowlistIdentity (sourceIdentity manifest) == Just (sha256 allowlist)) "composed bank allowlist differs from the manifest's source identity"
  elf <- B.readFile (output </> "kernel.elf")
  require (B.length allowlist <= 1024*1024 && B.length elf <= 4*1024*1024) "bank allowlist or kernel.elf exceeds its size bound"
  report <- either (P.reject . ("bank ELF allowlist check failed before USB: "++)) pure (checkBankFile allowlist elf)
  case (violations report, policy) of
    ([], _) -> pure (AllowlistPassed report)
    (_, OverrideAllowlist reason) -> pure (AllowlistOverridden reason report)
    (found, EnforceAllowlist) -> P.reject
      ("bank ELF allowlist refused the build before USB with " ++ show (length found) ++ " violations: "
        ++ unwords (map renderFinding (take 8 found)))

-- | Runs the pinned builder at `base` and returns its manifest after
-- 'validateReviewedContract'.
pinnedReviewedManifest :: ReviewedContract -> Payload -> Address -> IO RamPushManifest
pinnedReviewedManifest contract payload base = withPinnedReviewedBuild contract payload base (pure . pinnedManifest)

withPinnedReviewedBuild :: ReviewedContract -> Payload -> Address -> (PinnedBuild -> IO a) -> IO a
withPinnedReviewedBuild contract payload base action = do
  _ <- requireLivePayload (payloadAllocationSize payload)
  relinker <- runfilesRelinker payload
  withPinnedReviewedBuildUsing contract relinker base action

withPinnedReviewedBuildUsing :: ReviewedContract -> RamPushRelinker -> Address -> (PinnedBuild -> IO a) -> IO a
withPinnedReviewedBuildUsing contract relinker base action = do
  _ <- requireLivePayload (payloadAllocationSize (relinkerPayload relinker))
  withRelinkedBuildUsing relinker EnforceAllowlist base $ \built -> do
    validateReviewedContract contract (pinnedManifest built)
    action built

-- | The relinker's output without 'validateReviewedContract', after the bank
-- ELF allowlist check under `policy` for a payload that links the bank.
withRelinkedBuildUsing :: RamPushRelinker -> AllowlistPolicy -> Address -> (PinnedBuild -> IO a) -> IO a
withRelinkedBuildUsing relinker policy base action = withReviewedBuildDirectory payload $ \root directory -> do
  workDirectory <- lookupEnv "XM1_RUN_WORK"
  let tools = relinkerToolchain relinker
      environment =
        [ ("PATH",toolCoreutilsBin tools)
        , ("TMPDIR",root </> directory)
        , ("RAM_PUSH_BUILDER",relinkerBuilder relinker)
        , ("RAM_PUSH_CLANG",toolClang tools)
        , ("RAM_PUSH_LD_LLD",toolLdLld tools)
        , ("RAM_PUSH_OBJCOPY",toolObjcopy tools)
        , ("RAM_PUSH_NM",toolNm tools)
        , ("RAM_PUSH_OBJDUMP",toolObjdump tools)
        ] ++ [("XM1_RUN_WORK",work) | Just work <- [workDirectory]] ++ payloadRelinkInputs payload ++ concat [[("RB_RUST_ARCHIVE", rustBankArchive rust), ("RB_RUST_BUILD_FACTS", rustBankBuildFacts rust)] | Just rust <- [relinkerRust relinker]] ++ case payloadKind payload of
          UsbToggle ->
            [ ("USB_TOGGLE_STUB", takeDirectory (relinkerScript relinker) </> "usb-toggle-stub.bin")
            , ("USB_TOGGLE_STUB_SYMBOLS", takeDirectory (relinkerScript relinker) </> "usb-toggle-stub.sym")
            ]
          Experiment -> [("RUSTC", takeDirectory (relinkerScript relinker) </> "experiment-rustc")]
          _ -> []
      command = (proc (toolBash tools) [relinkerScript relinker,hexWord (unAddress base),directory])
        { env = Just environment, cwd = Just root }
  (exitCode,_,errors) <- readCreateProcessWithExitCode command ""
  let diagnostics = unlines (dropBacktraces (filter (not . isPrefixOf "Warning: supplying the --target") (lines errors)))
      dropBacktraces stderrLines = case stderrLines of
        "HasCallStack backtrace:" : rest -> dropBacktraces (dropWhile (isPrefixOf "  ") rest)
        line : rest -> line : dropBacktraces rest
        [] -> []
  require (exitCode == ExitSuccess) ("pinned RAM-push builder failed before USB: "++drop (length diagnostics - 4096) diagnostics)
  let output = root </> directory
  let reviewedManifestPath = output </> "ram-push-manifest.json"
      reviewedRuntimePath = output </> "runtime.bin"
  reviewedDocument <- privateRegular "reviewed RAM-push manifest" reviewedManifestPath (512*1024)
  reviewedRuntime <- privateRegular "reviewed RAM-push runtime" reviewedRuntimePath (512*1024)
  reviewed <- parseRamPushManifest reviewedManifestPath reviewedDocument reviewedRuntime
  require (allocationSize reviewed == payloadAllocationSize payload) "relinked manifest is not the relinker's payload"
  require (manifestBankVariant reviewed == payloadBankVariant payload) "relinked manifest bank variant differs from the selected payload"
  allowlist <- case payloadBankVariant payload of
    Just variant -> checkRelinkedBank variant policy root output reviewed
    Nothing -> pure NoBankCode
  action (PinnedBuild reviewed reviewedDocument reviewedRuntime output allowlist)
  where payload = relinkerPayload relinker

authenticateReviewedManifest :: ReviewedContract -> RamAllocState -> RamPushManifest -> IO RamPushManifest
authenticateReviewedManifest contract allocation supplied = do
  require (allocationBase supplied == allocBase allocation) "manifest base differs from the retained allocation"
  validateReviewedContract contract supplied
  suppliedDocument <- privateRegular "supplied RAM-push manifest" (manifestPath supplied) (512*1024)
  suppliedRuntime <- privateRegular "supplied RAM-push runtime" (runtimePath supplied) (512*1024)
  payload <- requirePayload (allocSize allocation)
  withPinnedReviewedBuild contract payload (allocBase allocation) $ \pinned -> do
    requireReviewedBytes suppliedDocument suppliedRuntime (pinnedDocument pinned) (pinnedRuntime pinned)
    pure supplied

authenticateReviewedState :: ReviewedContract -> RamPushState -> IO ()
authenticateReviewedState contract state = do
  payload <- requireLivePayload (stateSize state)
  require (publicationContractDigest (statePublications state) == reviewedPublicationContractDigest contract) "installed state publication contract differs from the compiled reviewed contract"
  require (stateEntries state == payloadEntries payload (stateBase state)) "installed state entry offsets differ from the compiled reviewed layout"
  withPinnedReviewedBuild contract payload (stateBase state) $ \pinned ->
    requireReviewedState state (pinnedManifest pinned)

-- | Writes the pinned build at the retained base into `directory` as
-- `ram-push-manifest.json` and `runtime.bin`, mode 0600; returns the manifest path.
runRamRelink :: ReviewedContract -> RetainedAllocation -> FilePath -> IO FilePath
runRamRelink contract retained directory = do
  _ <- requireLivePayload (allocSize (retainedAllocation retained))
  requireUnconsumed retained
  payload <- requirePayload (allocSize (retainedAllocation retained))
  withPinnedReviewedBuild contract payload (allocBase (retainedAllocation retained)) $ \pinned -> do
    let path = directory </> "ram-push-manifest.json"
    writePrivateBytes (directory </> "runtime.bin") (pinnedRuntime pinned)
    writePrivateBytes path (pinnedDocument pinned)
    pure path

runRamPush :: ReviewedContract -> RetainedAllocation -> RamPushManifest -> Clock -> UsbApi -> FilePath -> IO RamPushOutcome
runRamPush contract retained supplied clock api directory = do
  let allocation = retainedAllocation retained
  authenticated <- try (requireLivePayload (allocSize allocation) >> requireUnconsumed retained >> authenticateReviewedManifest contract allocation supplied)
  case authenticated of
    Left (failure::SomeException) -> pure (RamPushRefused (displayException failure))
    Right manifest -> runRamPushWith xm1PeerCacheAvailability NoRamPushObserver allocation manifest clock api directory

runRamPushWith :: PeerCacheAvailability -> RamPushObserver -> RamAllocState -> RamPushManifest -> Clock -> UsbApi -> FilePath -> IO RamPushOutcome
runRamPushWith availability observer allocation manifest clock api directory
  | availability == PeerCacheUnbound = pure (RamPushRefused "X-M1 peer-core cache binding is unbound; no camera write sent")
  | Nothing <- payloadOfSize (allocSize allocation) = pure (RamPushRefused ("retained allocation size "++show (allocSize allocation)++" is no payload's extent"))
  | allocationSize manifest /= allocSize allocation = pure (RamPushRefused "manifest size differs from the retained allocation's extent")
  | allocationBase manifest /= allocBase allocation = pure (RamPushRefused "manifest base differs from the retained allocation")
  | Just _ <- payloadOfSize (allocSize allocation) = do
      payload <- payloadForManifest manifest
      let cap = ramPushJournalCapBytes payload
          count = payloadPublicationCount payload
          runtimeChunks = (allocationSize manifest+247) `div` 248
          allocationChunks = (allocSize allocation+247) `div` 248
          deadline = transferTimeoutMs * (200 + 2*count + 8*runtimeChunks + 4*allocationChunks)
      session <- newSession clock api directory cap deadline
      held <- newHeld
      active <- newIORef False
      opened <- newIORef Nothing
      result <- try $ mask $ \restore -> restore $ do
        live <- openLive session held
        writeIORef opened (Just live)
        (modelName,_) <- identityAndGate live
        require (modelName == allocProduct allocation) "allocation session product identity mismatch"
        slot <- preflight live (manifestPublications manifest)
        require (slot == allocSlotWord allocation) "callback slot differs from allocation state"
        guard <- allocationDigest live (allocBase allocation) (allocSize allocation)
        require (guard == allocGuard allocation) "retained allocation guard changed before upload"
        note session "ram-push-preflight" ("allocation state base and size, C0 identity, f7, table, slot and "++show count++" old words matched;writes=0")
        note session "allocation-owned" ("base="++hexWord (unAddress (allocBase allocation))++";size="++show (allocSize allocation))
        writeIORef active True
        uploadRuntime live manifest
        synchronizeUploaded live
        case observer of
          NoRamPushObserver -> pure ()
          BeforeRamPublication observe -> observe
          RequireTask1Initial (Task1Initial record claim empty) -> do
            let uncached (Address address) = Address (address .|. 0x40000000)
            actual <- readMemory live (uncached record) 212
            require (actual == empty) "Task1 uncached record differs before publication"
            claimed <- readMemory live (uncached claim) 4
            require (claimed == B.replicate 4 0) "Task1 uncached claim differs before publication"
            call <- readMemory live (Address CallLayout.experimentTask1PumpCallSite) 8
            require (call == B.pack (word32le CallLayout.experimentTask1PumpCallOldWord
              ++ word32le CallLayout.experimentTask1PumpCallNextWord))
              "Task1 stock call or continuation differs before publication"
        nonce <- pure (nonceFor manifest)
        mailbox <- retargetOutputCall live (allocationBase manifest) (allocationSize manifest) (unAddress (installEntry (manifestEntries manifest))) nonce
        installed <- mailboxStatus payload mailbox nonce 1
        unless installed $ do
          writeIORef active False
          P.reject "installer refused before publication: CPU1 park rendezvous timed out"
        forM_ (manifestPublications manifest) $ \publication -> do
          current <- wordAt <$> readMemory live (publicationAddress publication) 4
          require (current == unWordValue (publicationNew publication)) ("installed word readback mismatch at "++hexWord (unAddress (publicationAddress publication)))
        statePath <- writeStateFile directory (RamPushState (manifestDigest manifest) (runtimeDigest manifest) (allocBase allocation) (allocSize allocation) (manifestEntries manifest) (manifestPublications manifest) slot bootstrapBytes nonce (manifestBankVariant manifest))
        note session "ram-push-installed" ("state="++statePath++";publications="++show count)
        writeIORef active False
        pure statePath
      isActive <- readIORef active
      liveForCleanup <- if isActive then pure Nothing else readIORef opened
      cleanupFailures <- cleanupHost session held liveForCleanup
      case (result,cleanupFailures) of
        (_, failure:_) -> do
          let message = "cleanup uncertain: "++failure
          _ <- try (recordWithin cap directory "ram-push-stop" (message++";allocation-active="++show isActive)) :: IO (Either SomeException ())
          pure (RamPushUncertain message)
        (Right path,[]) -> pure (RamPushInstalled path)
        (Left (failure::SomeException),[]) -> do
          let message = displayException failure
          _ <- try (recordWithin cap directory "ram-push-stop" (message++";allocation-active="++show isActive)) :: IO (Either SomeException ())
          pure (if isActive then RamPushUncertain message else RamPushRefused message)

closeLive :: Live -> IO ()
closeLive (Live session device sid) = do
  _ <- tx session (P.controlTransfer (P.control 0xc4 2 sid)) 12
  _ <- tx session (P.BulkIn (inputEndpoint (descriptors device)) 2) 2
  pure ()

-- Host cleanup outside the session's deadline, through the session's provider
-- gate, so nothing enters the provider after an abandoned call.
cleanupHost :: Session -> Held -> Maybe Live -> IO [String]
cleanupHost session held live = do
  failures <- newIORef []
  let attempt label action = action `catch` \(failure::SomeException) ->
        modifyIORef' failures (++[label++": "++displayException failure])
  forM_ live (attempt "protocol close" . closeLive)
  releaseHeld held (sessionApi session) (\label action -> attempt label (hostStage session label action))
  readIORef failures

runRamFree :: RetainedAllocation -> Clock -> UsbApi -> FilePath -> IO RamFreeOutcome
runRamFree retained clock api directory = do
  unconsumed <- try (requireLivePayload (allocSize (retainedAllocation retained)) >> requireUnconsumed retained)
  case unconsumed of
    Left (failure::SomeException) -> pure (RamFreeRefused (displayException failure))
    Right () -> do
      outcome <- runRamFreeWith xm1PeerCacheAvailability (retainedAllocation retained) clock api directory
      case outcome of
        RamFreeRefused _ -> pure outcome
        RamFreed -> consume FreeEndFreed "allocation freed" outcome
        RamFreeUncertain reason -> consume FreeEndUncertain reason outcome
  where
    consume end reason outcome = do
      written <- try (writeConsumedMarker retained end)
      pure $ case written of
        Right () -> outcome
        Left (failure::SomeException) -> RamFreeUncertain (reason++";consumed marker not written: "++displayException failure)

runRamFreeWith :: PeerCacheAvailability -> RamAllocState -> Clock -> UsbApi -> FilePath -> IO RamFreeOutcome
runRamFreeWith availability allocation clock api directory
  | availability == PeerCacheUnbound = pure (RamFreeRefused "X-M1 peer-core cache binding is unbound; no camera write sent")
  | Nothing <- payloadOfSize (allocSize allocation) = pure (RamFreeRefused ("retained allocation size "++show (allocSize allocation)++" is no payload's extent"))
  | Just payload <- payloadOfSize (allocSize allocation) = do
      let chunks = (allocSize allocation+247) `div` 248
          cap = ramFreeJournalCapBytes payload
          deadline = transferTimeoutMs*(200 + 4*chunks)
      session <- newSession clock api directory cap deadline
      held <- newHeld
      active <- newIORef False
      opened <- newIORef Nothing
      result <- try $ mask $ \restore -> restore $ do
        live <- openLive session held
        writeIORef opened (Just live)
        (modelName,_) <- identityAndGate live
        require (modelName == allocProduct allocation) "allocation session product identity mismatch"
        slot <- preflightSlot live
        require (slot == allocSlotWord allocation) "callback slot differs from allocation state"
        guard <- allocationDigest live (allocBase allocation) (allocSize allocation)
        require (guard == allocGuard allocation) "retained allocation guard changed; ram-free requires an unmodified block"
        writeIORef active True
        -- Stock free leaves the payload intact; the tag makes this state's guard
        -- fail for any later ram-free or ram-push.
        writeVerified live (allocBase allocation) consumedAllocationTag
        freeReply <- bootstrapCall live freeBootstrapBytes (unAddress (allocBase allocation))
        requireGenericCallbackReply freeReply
        slotAfter <- wordAt <$> readMemory live callbackSlotAddress 4
        require (slotAfter == unWordValue slot) "callback slot changed during allocation free"
        writePrivateBytes (directory </> "ram-free-state.json") (C.pack "{\"schema\":1,\"status\":\"freed\"}\n")
        note session "ram-free-complete" ("base="++hexWord (unAddress (allocBase allocation)))
        writeIORef active False
      isActive <- readIORef active
      liveForCleanup <- if isActive then pure Nothing else readIORef opened
      cleanupFailures <- cleanupHost session held liveForCleanup
      case (result,cleanupFailures) of
        (_, failure:_) -> pure (RamFreeUncertain ("cleanup uncertain: "++failure))
        (Right (),[]) -> pure RamFreed
        (Left (failure::SomeException),[]) -> do
          let message = displayException failure
          _ <- try (recordWithin cap directory "ram-free-stop" (message++";free-started="++show isActive)) :: IO (Either SomeException ())
          pure (if isActive then RamFreeUncertain message else RamFreeRefused message)

runRamUnload :: ReviewedContract -> RamPushState -> Clock -> UsbApi -> FilePath -> IO RamUnloadOutcome
runRamUnload contract state clock api directory = do
  authenticated <- try (authenticateReviewedState contract state)
  case authenticated of
    Left (failure::SomeException) -> pure (RamUnloadRefused (displayException failure))
    Right () -> runRamUnloadWith xm1PeerCacheAvailability state clock api directory

runRamUnloadWith :: PeerCacheAvailability -> RamPushState -> Clock -> UsbApi -> FilePath -> IO RamUnloadOutcome
runRamUnloadWith availability state clock api directory
  | availability == PeerCacheUnbound = pure (RamUnloadRefused "X-M1 peer-core cache binding is unbound; no camera write sent")
  | Nothing <- payloadOfSize (stateSize state) = pure (RamUnloadRefused ("installed state size "++show (stateSize state)++" is no payload's extent"))
  | Just _ <- payloadOfSize (stateSize state) = do
      payload <- payloadWithPublications (stateBankVariant state) (stateBase state)
        (stateSize state) (statePublications state)
      let count = payloadPublicationCount payload
          cap = ramUnloadJournalCapBytes payload; deadline = transferTimeoutMs*(600 + 2*count)
      session <- newSession clock api directory cap deadline
      held <- newHeld
      active <- newIORef False
      opened <- newIORef Nothing
      result <- try $ mask $ \restore -> restore $ do
        live <- openLive session held
        writeIORef opened (Just live)
        _ <- identityAndGate live
        slot <- preflightForUnload live state
        writeIORef active True
        nonce <- pure ((stateNonce state + 1) .&. 0x00ffffff)
        mailbox <- retargetOutputCall live (stateBase state) (stateSize state) (unAddress (rollbackEntry (stateEntries state))) nonce
        rolledBack <- mailboxStatus payload mailbox nonce 2
        unless rolledBack $ do
          writeIORef active False
          P.reject "installer refused before rollback: CPU1 park rendezvous timed out"
        forM_ (statePublications state) $ \publication -> do
          current <- wordAt <$> readMemory live (publicationAddress publication) 4
          require (current == unWordValue (publicationOld publication)) ("rollback readback mismatch at "++hexWord (unAddress (publicationAddress publication)))
        slotAfter <- wordAt <$> readMemory live callbackSlotAddress 4
        require (slotAfter == unWordValue slot) "callback slot changed during unload"
        note session "ram-unload-complete" (show count++" old words verified and callback slot restored; allocation retained until power-off")
        writePrivateBytes (directory </> "ram-unload-state.json") (C.pack "{\"schema\":1,\"status\":\"rolled-back\",\"allocation\":\"retained-until-power-off\"}\n")
        writeIORef active False
      isActive <- readIORef active
      liveForCleanup <- if isActive then pure Nothing else readIORef opened
      cleanupFailures <- cleanupHost session held liveForCleanup
      case (result,cleanupFailures) of
        (_, failure:_) -> do
          let message = "cleanup uncertain: "++failure
          _ <- try (recordWithin cap directory "ram-unload-stop" (message++";rollback-started="++show isActive)) :: IO (Either SomeException ())
          pure (RamUnloadUncertain message)
        (Right (),[]) -> pure RamUnloaded
        (Left (failure::SomeException),[]) -> do
          let message = displayException failure
          _ <- try (recordWithin cap directory "ram-unload-stop" (message++";rollback-started="++show isActive)) :: IO (Either SomeException ())
          pure (if isActive then RamUnloadUncertain message else RamUnloadRefused message)

preflightForUnload :: Live -> RamPushState -> IO WordValue
preflightForUnload live state = do
  require (stateBootstrap state == bootstrapBytes) "state bootstrap identity mismatch"
  table <- wordAt <$> readMemory live callbackTablePointerAddress 4
  require (table == unAddress callbackTableAddress) "query callback table pointer mismatch"
  slot <- wordAt <$> readMemory live callbackSlotAddress 4
  require (slot == unWordValue (stateSlotWord state)) "query callback slot differs from state"
  forM_ (statePublications state) $ \publication -> do
    current <- wordAt <$> readMemory live (publicationAddress publication) 4
    require (current == unWordValue (publicationNew publication)) ("active publication mismatch at "++hexWord (unAddress (publicationAddress publication)))
  pure (WordValue slot)
