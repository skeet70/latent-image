{-# LANGUAGE DeriveGeneric #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Stock media-route diagnostics through the RAM-push bridge.
module Main (main) where

import Control.Applicative ((<|>))
import Control.DeepSeq (NFData (..), force)
import Control.Exception (IOException, SomeException, displayException, evaluate, finally, try)
import Control.Monad (forM, forM_, replicateM, replicateM_, unless, when)
import qualified Crypto.Hash.SHA256 as SHA256
import Data.Aeson (FromJSON (..), Result (..), Value (..), encode, fromJSON, object, toJSON, (.=))
import qualified Data.Aeson as A
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.Aeson.Types as AT
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import qualified Data.ByteString.Lazy as BL
import Data.Foldable (toList)
import Data.IORef (IORef, modifyIORef', newIORef, readIORef, writeIORef)
import Data.List (find, isInfixOf, isPrefixOf, isSuffixOf, nub)
import qualified Data.Map.Strict as Map
import Data.Maybe (fromMaybe, isJust, isNothing, mapMaybe)
import qualified Data.Text as T
import qualified Data.Text.Encoding as TE
import Data.Word (Word32, Word64, Word8)
import Emulation.BridgeClient (Bridge (..), BridgeStopped (..), Fields, asObject, call, command, decodeHex, event, harness, num, objectAt, readMemory, require, send, textAt)
import qualified Emulation.CaptureStream as CS
import Emulation.CompactPlayReadback (readCompactPlay, readPlayFiles)
import Emulation.PlayPlan (Browsing (..), PlayPlan (..), parsePlan)
import Emulation.ServiceCommand (runServiceCommands)
import Emulation.SwitchWatch (SwitchWatch (..), runSwitchWatch)
import qualified Emulation.ComposedUnit as CU
import qualified Emulation.MediaInspection as MI
import qualified Emulation.PlaybackDecode as PD
import qualified Emulation.PlaybackDevice as PJ
import qualified Emulation.PlaybackOwned as PO
import Emulation.PresentationSites (presentationSitesArguments)
import qualified PlaybackContract as PC
import GHC.Generics (Generic)
import Numeric (readHex, showHex)
import qualified Replacement.FileService.Cold as FS
import qualified Replacement.ModalRuntime.TaskRecords as TR
import Replacement.RootTask.ReadRam (planWindows)
import qualified SdBootCard as SD
import System.Directory (canonicalizePath, createDirectory, createDirectoryIfMissing, doesFileExist, doesPathExist, makeAbsolute)
import System.Environment (getArgs, getEnvironment)
import System.Exit (ExitCode (..), exitWith)
import System.FilePath (takeDirectory, takeFileName, splitDirectories, (</>))
import System.IO (IOMode (..), SeekMode (..), hClose, hPutStrLn, hSeek, openBinaryFile, stderr, withBinaryFile)
import System.Posix.Files (fileID, fileSize, getSymbolicLinkStatus, isRegularFile, modificationTimeHiRes)
import System.Process (CreateProcess (..), StdStream (..), callProcess, createProcess, proc, waitForProcess)

-- Inputs ------------------------------------------------------------------------------------

data Route = PlayRoute | ShutterContactRoute | ShutterSequenceRoute deriving (Eq)

routeName :: Route -> String
routeName PlayRoute = "play"
routeName ShutterContactRoute = "s2"
routeName ShutterSequenceRoute = "s1-s2"

routeInput :: Route -> Value
routeInput PlayRoute = command "key" ["key" .= ("play" :: T.Text)]
routeInput ShutterContactRoute = command "key" ["key" .= ("full-press" :: T.Text)]
routeInput ShutterSequenceRoute = command "shutter-sequence" []

newtype Digest = Digest String deriving (Eq, Show)

-- | A run document the bridge receives unchanged as `--run`.
newtype RunDocumentPath = RunDocumentPath FilePath

newtype NativeSdGatePath = NativeSdGatePath FilePath

data ColdPlaybackPaths = ColdPlaybackPaths FilePath FilePath FilePath
data ColdFileServicePath = ColdFileServicePath FS.FileServiceCut FilePath

data ComposedCapture = ComposedCapture FilePath FilePath

-- | Row width of a `raw16-index-ramp12` sensor raster: sample i of the row-major raster holds i mod 4096.
newtype RampRasterWidth = RampRasterWidth Int deriving (Show)

data CaptureObservation
  = NoCaptureObservation | ContinuationObservation | SecondFilterObservation | SecondFilterSaveObservation
  deriving (Eq)

captureObservationEnabled :: CaptureObservation -> Bool
captureObservationEnabled = (/= NoCaptureObservation)

captureObservationName :: CaptureObservation -> T.Text
captureObservationName NoCaptureObservation = "none"
captureObservationName ContinuationObservation = "continuation"
captureObservationName SecondFilterObservation = "second-filter"
captureObservationName SecondFilterSaveObservation = "second-filter-save"

data Options = Options
  { optSdk :: FilePath
  , optBridgeSha :: Digest
  , optCard :: FilePath
  , optFirmware :: FilePath
  , optNand :: FilePath
  , optBootRom :: FilePath
  , optOutput :: FilePath
  , optRoute :: Route
  , optCheckpoints :: Maybe FilePath
  , optWindows :: Int
  , optShootWithoutLens :: Bool
  , optRunDocument :: Maybe RunDocumentPath
  , optRunDocumentSha :: Maybe Digest
  , optRamp :: Maybe RampRasterWidth
  , optCaptureObservation :: CaptureObservation
  , optInstalled :: Maybe FilePath
  , optOwnedPlayback :: Maybe FilePath
  , optNativeSdGate :: Maybe NativeSdGatePath
  , optColdPlayback :: Maybe ColdPlaybackPaths
  , optColdFileService :: Maybe ColdFileServicePath
  , optComposedCapture :: Maybe ComposedCapture
  , optPlayPlan :: PlayPlan
  , optBrowse :: [T.Text]
  , optToTerminal :: Bool
  , optServiceCommands :: [Word8]
  , optServiceWatch :: (Word32, Int)
  , optSwitchWatch :: Maybe SwitchWatch
  , optRead :: Bool
  , optTickRecords :: Bool
  , optPlug :: Bool
  , optAfterTerminal :: Int
  , optSetDial :: Bool
  , optMenuFirst :: Bool
  , optQuickMenu :: Bool
  , optNoPhoto :: Bool
  }

usage :: String
usage = unlines
  [ "media-route-smoke --sdk STORE --bridge-sha256 HEX --route play|s2|s1-s2 --output NEW_PRIVATE_DIR"
  , "  [--checkpoints DIR] [--windows N] [--shoot-without-lens] [--card IMG] [--firmware DAT]"
  , "  [--installed-nand NAND] [--boot-rom ROM] [--run-document JSON [--run-document-sha256 HEX]]"
  , "  [--expect-ramp12-width N]"
  , "  [--installed DIR --owned-playback PACKAGE_DIR] (requires --route play)"
  , "  [--native-sd-gate JSON] (fresh programmed NAND and SD boot, requires --route play)"
  , "  [--cold-playback PARENT_FFBOOT PLAYBACK_BIN PLAYBACK_ELF] (requires --native-sd-gate)"
  , "  [--cold-file-service FILE_SERVICE_ELF | --cold-file-service-tail FILE_SERVICE_ELF | --cold-file-read-workers FILE_SERVICE_ELF]"
  , "  (requires --native-sd-gate; --cold-file-service-tail checks every journal-build entry but mediamsg routing)"
  , "  [--capture-continuation-observation | --capture-second-filter-observation | --capture-second-filter-save-observation]"
  , "  (capture observation requires --route s1-s2 --windows 1)"
  , "  [--play-plan kd1|kd2|rt1|app1a|app1b|pl1|fb1|pl2|root1|kd3a|kd3b|kd4a|log|kd4b|sp1|adc1|clk1|in1|fb3|PLAN.json] [--menu-first] [--quick-menu] [--browse KEY,KEY...] [--no-read] [--no-plug] [--to-terminal] [--after-terminal SECONDS] [--tick-records] (keys after the photo, then the USB read, then the witness's test terminal; tick-records.json holds the trigger and reply words at each kernel tick)"
  , "  [--switch-watch PLAN_JSON SECONDS] (after the read: the plan's words round after round, POWER OFF after the first round, until a read fails or the board time is over; switch-watch.json; excludes --to-terminal)"
  , "  [--composed-elf ELF --composed-publications JSON] (requires capture observation or --native-sd-gate)"
  , "  [--service-command BYTE ADDRESS COUNT]... (after the plug, before the read; service-commands.json holds the camera's answer and COUNT bytes of guest memory at ADDRESS around it)"
  , "A native gate with \"cable\": \"out\" boots without the cable; the route plugs it in after the keys unless --no-plug, which also skips the read."
  , "--no-photo: PLAY on a card no photo comes from, 20 s, the USB read, 60 s more; no-photo.json holds the screen and the trigger at each step, and the photo's findings fail."
  , "Without --checkpoints the bridge uses private-data/emulator-checkpoints/xm1-ram-push-fujimod."
  , "Without --native-sd-gate it restores a matching keyed attach checkpoint or cold-boots and saves one."
  , "Without --run-document the bridge runs the SDK's share/fujimod-xm1/xm1-150.json." ]

parseOptions :: [String] -> IO Options
parseOptions = go Nothing Nothing Nothing Nothing defaults
  where
    defaults = Options "" (Digest "") "private-data/scratch/issue117-camera-fixture/DSCF3095-DCIM.img"
      "private-data/firmware/x-m1-1.50/FWUP0002.DAT" "private-data/analysis/x-m1-1.50/stored-f7/emulation/inputs/f7-1.nand"
      "private-data/analysis/x-m1-1.50/bootrom/bootrom-0x80000000-4000.bin" "" PlayRoute Nothing 12 False Nothing Nothing Nothing NoCaptureObservation Nothing Nothing Nothing Nothing Nothing Nothing Rt1 [] False [] (0, 0) Nothing True False True 0 True False False False
    hex v = length v == 64 && all (`elem` ("0123456789abcdef" :: String)) v
    go (Just sdk) (Just sha) (Just output) (Just route) o []
      | isJust (optSwitchWatch o) && (optToTerminal o || not (optPlug o)) =
          usageError "--switch-watch needs the cable and excludes --to-terminal"
      | captureObservationEnabled (optCaptureObservation o) && (route /= ShutterSequenceRoute || optWindows o /= 1) =
          usageError "capture observation requires --route s1-s2 --windows 1"
      | isJust (optComposedCapture o) && not (captureObservationEnabled (optCaptureObservation o) || isJust (optNativeSdGate o)) =
          usageError "--composed-elf requires capture observation or --native-sd-gate"
      | isJust (optColdFileService o) && not (isJust (optNativeSdGate o)) =
          usageError "--cold-file-service requires --native-sd-gate"
      | isJust (optColdPlayback o) && not (isJust (optNativeSdGate o)) =
          usageError "--cold-playback requires --native-sd-gate"
      | Just (ColdFileServicePath FS.ReadWorkersOnly _) <- optColdFileService o, isJust (optColdPlayback o) =
          usageError "--cold-file-read-workers requires stock playback"
      | isJust (optNativeSdGate o) && route /= PlayRoute =
          usageError "--native-sd-gate requires --route play"
      | isJust (optNativeSdGate o) && (isJust (optInstalled o) || isJust (optOwnedPlayback o)) =
          usageError "--native-sd-gate cannot be combined with an installed playback package"
      | otherwise = case PO.selection (route == PlayRoute) (optInstalled o) (optOwnedPlayback o) of
          Left problem -> usageError problem
          Right _ -> pure o { optSdk = sdk, optBridgeSha = sha, optOutput = output, optRoute = route }
    go _ _ _ _ _ [] = usageError "--sdk, --bridge-sha256, --output and --route are required"
    go _ h out r o ("--sdk" : v : rest) = go (Just v) h out r o rest
    go s _ out r o ("--bridge-sha256" : v : rest)
      | hex v = go s (Just (Digest v)) out r o rest
    go s h _ r o ("--output" : v : rest) = go s h (Just v) r o rest
    go s h out _ o ("--route" : "play" : rest) = go s h out (Just PlayRoute) o rest
    go s h out _ o ("--route" : "s2" : rest) = go s h out (Just ShutterContactRoute) o rest
    go s h out _ o ("--route" : "s1-s2" : rest) = go s h out (Just ShutterSequenceRoute) o rest
    go s h out r o ("--checkpoints" : v : rest) = go s h out r o { optCheckpoints = Just v } rest
    go s h out r o ("--windows" : v : rest)
      | [(n, "")] <- reads v, n >= 1, n <= 30 = go s h out r o { optWindows = n } rest
    go s h out r o ("--shoot-without-lens" : rest) = go s h out r o { optShootWithoutLens = True } rest
    go s h out r o ("--capture-continuation-observation" : rest) =
      selectObservation ContinuationObservation s h out r o rest
    go s h out r o ("--capture-second-filter-observation" : rest) =
      selectObservation SecondFilterObservation s h out r o rest
    go s h out r o ("--capture-second-filter-save-observation" : rest) =
      selectObservation SecondFilterSaveObservation s h out r o rest
    go s h out r o ("--card" : v : rest) = go s h out r o { optCard = v } rest
    go s h out r o ("--firmware" : v : rest) = go s h out r o { optFirmware = v } rest
    go s h out r o ("--installed-nand" : v : rest) = go s h out r o { optNand = v } rest
    go s h out r o ("--native-sd-gate" : v : rest)
      | not (isJust (optNativeSdGate o)) = go s h out r o { optNativeSdGate = Just (NativeSdGatePath v) } rest
    go s h out r o ("--cold-playback" : parent : runtime : elf : rest)
      | not (isJust (optColdPlayback o)) = go s h out r o { optColdPlayback = Just (ColdPlaybackPaths parent runtime elf) } rest
    go s h out r o ("--cold-file-service" : elf : rest)
      | not (isJust (optColdFileService o)) = go s h out r o { optColdFileService = Just (ColdFileServicePath FS.WholeFileService elf) } rest
    go s h out r o ("--cold-file-service-tail" : elf : rest)
      | not (isJust (optColdFileService o)) = go s h out r o { optColdFileService = Just (ColdFileServicePath FS.WholeFileServiceJournalTail elf) } rest
    go s h out r o ("--cold-file-read-workers" : elf : rest)
      | not (isJust (optColdFileService o)) = go s h out r o { optColdFileService = Just (ColdFileServicePath FS.ReadWorkersOnly elf) } rest
    go s h out r o ("--installed" : v : rest) = go s h out r o { optInstalled = Just v } rest
    go s h out r o ("--owned-playback" : v : rest) = go s h out r o { optOwnedPlayback = Just v } rest
    go s h out r o ("--composed-elf" : elf : "--composed-publications" : publications : rest)
      | isNothing (optComposedCapture o) = go s h out r o { optComposedCapture = Just (ComposedCapture elf publications) } rest
    go s h out r o ("--play-plan" : v : rest)
      | Just plan <- parsePlan v = go s h out r o { optPlayPlan = plan } rest
      | ".json" `isSuffixOf` v = do
          file <- BL.readFile v
          windows <- either (usageError . ((v ++ ": ") ++)) pure (A.eitherDecode file >>= AT.parseEither planWindows)
          go s h out r o { optPlayPlan = Listed windows } rest
    go s h out r o ("--browse" : v : rest)
      | names <- T.splitOn "," (T.pack v), all (`elem` ["left", "right", "wait", "left-frames", "right-frames"]) names = go s h out r o { optBrowse = names } rest
    go s h out r o ("--no-read" : rest) = go s h out r o { optRead = False } rest
    go s h out r o ("--no-plug" : rest) = go s h out r o { optPlug = False, optRead = False } rest
    go s h out r o ("--no-photo" : rest) = go s h out r o { optNoPhoto = True } rest
    go s h out r o ("--tick-records" : rest) = go s h out r o { optTickRecords = True } rest
    go s h out r o ("--after-terminal" : v : rest)
      | [(seconds, "")] <- reads v, seconds >= 0 = go s h out r o { optAfterTerminal = seconds } rest
    go s h out r o ("--no-dial" : rest) = go s h out r o { optSetDial = False } rest
    go s h out r o ("--menu-first" : rest) = go s h out r o { optMenuFirst = True } rest
    go s h out r o ("--quick-menu" : rest) = go s h out r o { optQuickMenu = True } rest
    go s h out r o ("--service-command" : code : address : count : rest)
      | [(byte, "")] <- reads code, byte >= 0, byte < (256 :: Int), [(at, "")] <- reads address, [(size, "")] <- reads count =
          go s h out r o { optServiceCommands = optServiceCommands o ++ [fromIntegral byte], optServiceWatch = (at, size) } rest
    go s h out r o ("--switch-watch" : plan : v : rest)
      | [(seconds, "")] <- reads v = go s h out r o { optSwitchWatch = Just (SwitchWatch plan seconds) } rest
    go s h out r o ("--to-terminal" : rest) = go s h out r o { optToTerminal = True } rest
    go s h out r o ("--boot-rom" : v : rest) = go s h out r o { optBootRom = v } rest
    go s h out r o ("--run-document" : v : rest) = go s h out r o { optRunDocument = Just (RunDocumentPath v) } rest
    go s h out r o ("--run-document-sha256" : v : rest)
      | hex v = go s h out r o { optRunDocumentSha = Just (Digest v) } rest
    go s h out r o ("--expect-ramp12-width" : v : rest)
      | [(n, "")] <- reads v, n >= 2, n <= 0x4000 = go s h out r o { optRamp = Just (RampRasterWidth n) } rest
    go _ _ _ _ _ (argument : _) = usageError ("unknown or invalid argument " ++ argument)
    selectObservation selected s h out r o rest
      | optCaptureObservation o == NoCaptureObservation || optCaptureObservation o == selected =
          go s h out r o { optCaptureObservation = selected } rest
      | otherwise = usageError "capture observation modes conflict"
    usageError message = ioError (userError (message ++ "\n" ++ usage))

-- | DCIM/963_FUJI/DSCF3095.JPG as independently verified on the host.
fixtureFolder, fixtureName :: B.ByteString
fixtureFolder = "963_FUJI   "
fixtureName = "DSCF3095JPG"

fixtureBytes :: Word32
fixtureBytes = 3515192

fixtureSha :: Digest
fixtureSha = Digest "40bc1f32a0091307e1d2e18b5855ce110373afa60d81878296ee62f7e2f05969"

-- | Re-holding P stores the same ADC3 sample that is already held; FujiMod's setter only replaces
-- the converter's external sample (emulator/src/session/inputs.rs:25-35, emulator-exr2-io/src/adc/
-- controller.rs:54-56). The bridge then advances its fixed MODE_DIAL_SETTLE of 40,000,000 instructions.
windowDial :: T.Text
windowDial = "P"


-- Hex, digests and little-endian fields ---------------------------------------------------

hexByte :: Word8 -> String
hexByte w = let s = showHex w "" in if length s == 1 then '0' : s else s

hexBytes :: B.ByteString -> String
hexBytes = concatMap hexByte . B.unpack

digest :: B.ByteString -> Digest
digest = Digest . hexBytes . SHA256.hash

fileDigest :: FilePath -> IO Digest
fileDigest path = Digest . hexBytes . SHA256.hashlazy <$> BL.readFile path

digestText :: Digest -> String
digestText (Digest d) = d


le :: B.ByteString -> Int -> Int -> Word64
le bytes offset width = foldr (\i acc -> acc `shiftL` 8 .|. fromIntegral (B.index bytes (offset + i))) 0 [0 .. width - 1]

hex32 :: Word32 -> String
hex32 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

parseHex32 :: T.Text -> Maybe Word32
parseHex32 text = case T.unpack text of
  '0' : 'x' : digits | [(value, "")] <- readHex digits -> Just value
  _ -> Nothing

data StartupJournalPlan = StartupJournalPlan
  { journalCardSectors :: Word32
  , journalSlotA :: MI.SectorExtent
  , journalSlotB :: MI.SectorExtent
  , journalSlotASha :: T.Text
  , journalSlotBSha :: T.Text
  , journalWrites :: [Word32]
  }

-- | Whether the bridge raises the cable before its ready event or the route plugs it in after the photo.
data CableAtReady = CableIn | CableOut deriving Eq

data NativeGateSpec = NativeGateSpec
  { gateStartupJournal :: Maybe StartupJournalPlan
  , gateCable :: CableAtReady
  , gateSites :: Map.Map Word32 T.Text
  }

data JournalEvidence = JournalEvidence
  { evidencePassed :: Bool
  , evidenceObserved :: [Word32]
  , evidenceComplete :: Bool
  , evidenceReason :: Maybe T.Text
  }

parseJournalEvidence :: Value -> Maybe JournalEvidence
parseJournalEvidence (Object fields) = do
  journal <- objectAt "startup_journal" fields
  passed <- num "passed" journal
  complete <- num "complete" journal
  observed <- case KM.lookup "observed" journal of
    Just (Array items) -> mapM word32 (toList items)
    _ -> Nothing
  let reason = case KM.lookup "reason" journal of
        Just (String text) -> Just text
        _ -> Nothing
  pure (JournalEvidence passed observed complete reason)
  where
    word32 value = case fromJSON value of
      Success lba -> Just lba
      Error _ -> Nothing
parseJournalEvidence _ = Nothing

parseNativeGate :: Value -> Either String NativeGateSpec
parseNativeGate (Object fields) = do
  journal <- case KM.lookup "startup_journal" fields of
    Nothing -> Right Nothing
    Just Null -> Right Nothing
    Just (Object plan) -> Just <$> parseStartupJournal plan
    Just _ -> Left "native gate startup_journal is not an object"
  sites <- case objectAt "effects" fields >>= KM.lookup "sites" of
    Nothing -> Right Map.empty
    Just (Object table) -> Map.fromList <$> mapM site (KM.toList table)
    Just _ -> Left "native gate effects.sites is not an object"
  cable <- case KM.lookup "cable" fields of
    Nothing -> Right CableIn
    Just (String "in") -> Right CableIn
    Just (String "out") -> Right CableOut
    Just _ -> Left "native gate cable is neither in nor out"
  Right (NativeGateSpec journal cable sites)
  where
    site (name, String label) = maybe (Left ("native gate site " ++ T.unpack (K.toText name) ++ " is not a hex address"))
      (\address -> Right (address, label)) (parseHex32 (K.toText name))
    site _ = Left "native gate effects.sites has a non-text label"
parseNativeGate _ = Left "native gate is not an object"

parseStartupJournal :: Fields -> Either String StartupJournalPlan
parseStartupJournal plan = do
  card <- maybe (Left "startup journal lacks card_sectors") Right (num "card_sectors" plan)
  first <- maybe (Left "startup journal lacks first_lba") Right (num "first_lba" plan)
  firstSha <- maybe (Left "startup journal lacks slot_a_sha256") Right (textAt "slot_a_sha256" plan)
  secondSha <- maybe (Left "startup journal lacks slot_b_sha256") Right (textAt "slot_b_sha256" plan)
  writes <- case KM.lookup "writes" plan of
    Just (Array items) -> mapM address (toList items)
    _ -> Left "startup journal lacks its ordered writes"
  unless (not (null writes) && all (\lba -> lba == first || lba == first + 8) writes)
    (Left "startup journal writes leave the two slots")
  slotA <- either Left Right (MI.sectorExtent card first 8)
  slotB <- either Left Right (MI.sectorExtent card (first + 8) 8)
  Right (StartupJournalPlan card slotA slotB firstSha secondSha writes)
  where
    address value = case fromJSON value of
      Success lba -> Right lba
      Error _ -> Left "startup journal write is not a sector address"


-- Journal -------------------------------------------------------------------------------------

type Journal = CS.Journal

note :: Journal -> T.Text -> Value -> IO ()
note = CS.note

-- Card through media-read ---------------------------------------------------------------------

newtype Sector = Sector Word32 deriving (Eq, Ord, Show)
newtype Cluster = Cluster Word32 deriving (Eq, Ord, Show)

-- | Half-open sector extent.
data Extent = Extent { extentFirst :: Sector, extentSectors :: Word32 } deriving (Eq, Show)

extentValue :: Extent -> Value
extentValue (Extent (Sector first) count) = object ["first" .= first, "sectors" .= count]

data Volume = Volume
  { volStart :: Sector
  , volClusterSectors :: Word32
  , volReserved :: Word32
  , volFats :: Word32
  , volFatSectors :: Word32
  , volRootCluster :: Cluster
  , volTotalSectors :: Word32
  , volDataClusters :: Word32
  }

volumeValue :: Volume -> Value
volumeValue v = object
  [ "sectors_per_cluster" .= volClusterSectors v, "reserved_sectors" .= volReserved v, "fats" .= volFats v
  , "fat_sectors" .= volFatSectors v, "root_cluster" .= (let Cluster c = volRootCluster v in c)
  , "total_sectors" .= volTotalSectors v, "start_sector" .= volumeStart v, "data_start" .= dataStart v ]

volumeStart :: Volume -> Word32
volumeStart v = let Sector s = volStart v in s

dataStart :: Volume -> Word32
dataStart v = volumeStart v + volReserved v + volFats v * volFatSectors v

clusterSector :: Volume -> Cluster -> Sector
clusterSector v (Cluster c) = Sector (dataStart v + (c - 2) * volClusterSectors v)

sectorSignature :: B.ByteString -> Bool
sectorSignature bytes = B.length bytes == 512 && B.drop 510 bytes == "\x55\xaa"

parseBootPartition :: Word64 -> B.ByteString -> Either String (Sector, Word64)
parseBootPartition capacity mbr
  | not (sectorSignature mbr) = Left "invalid MBR signature"
  | B.index mbr 446 `notElem` [0,0x80] || B.index mbr 450 /= 0x0c = Left "expected a primary FAT32 LBA partition"
  | B.any (/=0) (B.take (3*16) (B.drop 462 mbr)) = Left "expected only one MBR partition"
  | otherwise = do
      geometry <- SD.cardGeometry capacity
      if first == SD.partitionStart && size == SD.geometryPartitionSectors geometry
        then Right (Sector (fromIntegral first), SD.geometryFilesystemSectors geometry)
        else Left "MBR partition differs from the SD boot geometry"
  where
    first = le mbr 454 4
    size = le mbr 458 4

fat32BootMarker :: B.ByteString -> Bool
fat32BootMarker boot = B.take 8 (B.drop 82 boot) == "FAT32   "

parseVolume :: Sector -> Word64 -> B.ByteString -> Either String Volume
parseVolume origin@(Sector start) capacity boot
  | not (sectorSignature boot) = Left "boot sector lacks 55aa"
  | le boot 11 2 /= 512 = Left "bytes per sector is not 512"
  | not (fat32BootMarker boot) = Left "file-system type is not FAT32"
  | le boot 17 2 /= 0 || le boot 22 2 /= 0 = Left "FAT12/16 fields are nonzero"
  | spc == 0 || fats == 0 || fatSectors == 0 = Left "zero geometry field"
  | start /= 0 && (le boot 28 4 /= fromIntegral start || total /= capacity) = Left "FAT32 volume differs from the SD boot geometry"
  | total > capacity || metadata >= total = Left "FAT32 extent exceeds the volume or has no data"
  | clusters < 1 || (clusters + 2) * 4 > fromIntegral fatSectors * 512 = Left "FAT32 data clusters exceed the FAT"
  | otherwise = Right (Volume origin spc reserved fats fatSectors (Cluster (fromIntegral (le boot 44 4))) (fromIntegral total) (fromIntegral clusters))
  where
    spc = fromIntegral (B.index boot 13)
    reserved = fromIntegral (le boot 14 2)
    fats = fromIntegral (B.index boot 16)
    fatSectors = fromIntegral (le boot 36 4)
    total = le boot 32 4
    metadata = fromIntegral reserved + fromIntegral fats * fromIntegral fatSectors
    clusters = (total - metadata) `div` fromIntegral spc

maxMediaRead :: Word32
maxMediaRead = 512

type SectorReader = Sector -> Word32 -> IO B.ByteString

readSectors :: Bridge -> SectorReader
readSectors _ _ 0 = pure B.empty
readSectors bridge (Sector first) count = B.concat <$> mapM chunk (takeWhile (< count) (iterate (+ maxMediaRead) 0))
  where
    chunk offset = do
      let n = min maxMediaRead (count - offset)
          at = first + offset
      reply <- call bridge (command "media-read" ["first" .= at, "count" .= n])
      require (num "first" reply == Just at && num "count" reply == Just n) "media-read echoed a different extent"
      bytes <- either (harness . ("media-read: " ++)) pure (maybe (Left "missing bytes") decodeHex (textAt "bytes" reply))
      require (B.length bytes == fromIntegral n * 512) "media-read returned a different length"
      pure bytes

data Card = Card { cardRead :: SectorReader, cardVolume :: Volume, cardFat :: IORef (Map.Map Word32 B.ByteString) }

fatEntry :: Card -> Cluster -> IO Word32
fatEntry card (Cluster c) = do
  let offset = fromIntegral c * 4 :: Word64
      sector = volumeStart (cardVolume card) + volReserved (cardVolume card) + fromIntegral (offset `div` 512)
      within = fromIntegral (offset `mod` 512)
  cached <- Map.lookup sector <$> readIORef (cardFat card)
  bytes <- case cached of
    Just b -> pure b
    Nothing -> do
      b <- cardRead card (Sector sector) 1
      modifyIORef' (cardFat card) (Map.insert sector b)
      pure b
  pure (fromIntegral (le bytes within 4) .&. 0x0fffffff)

chain :: Card -> Cluster -> Int -> IO [Cluster]
chain card start limit = go start 0 []
  where
    go cluster@(Cluster c) n acc
      | c < 2 = harness ("FAT chain reaches reserved cluster " ++ show c)
      | c - 2 >= volDataClusters (cardVolume card) = harness ("FAT chain reaches a cluster outside the volume " ++ show c)
      | n >= limit = harness "FAT chain exceeds its bound"
      | otherwise = do
          next <- fatEntry card cluster
          if next >= 0x0ffffff8 then pure (reverse (cluster : acc))
          else if next == 0 || next == 0x0ffffff7 then harness ("FAT chain at cluster " ++ show c ++ " is free or bad")
          else go (Cluster next) (n + 1) (cluster : acc)

runsOf :: [Cluster] -> [(Cluster, Word32)]
runsOf [] = []
runsOf (Cluster c : rest) = go c 1 rest
  where
    go s n (Cluster x : xs) | x == s + n = go s (n + 1) xs
    go s n xs = (Cluster s, n) : runsOf xs

extentsOf :: Volume -> [Cluster] -> [Extent]
extentsOf v clusters = [Extent (clusterSector v start) (n * volClusterSectors v) | (start, n) <- runsOf clusters]

readClusters :: Card -> [Cluster] -> IO B.ByteString
readClusters card clusters = B.concat <$> mapM readExtent (extentsOf (cardVolume card) clusters)
  where readExtent (Extent first n) = cardRead card first n

data DirEntry = DirEntry { entryName :: B.ByteString, entryAttributes :: Word8, entryCluster :: Cluster, entrySize :: Word32 }

entryValue :: DirEntry -> Value
entryValue e = object
  [ "name" .= C.unpack (entryName e), "attributes" .= entryAttributes e
  , "cluster" .= (let Cluster c = entryCluster e in c), "size" .= entrySize e ]

parseEntries :: B.ByteString -> [DirEntry]
parseEntries bytes = go 0
  where
    go off
      | off + 32 > B.length bytes || B.index bytes off == 0 = []
      | B.index bytes off == 0xe5 || attr == 0x0f || attr .&. 0x08 /= 0 = go (off + 32)
      | otherwise = DirEntry (B.take 11 e) attr cluster (fromIntegral (le e 28 4)) : go (off + 32)
      where
        e = B.take 32 (B.drop off bytes)
        attr = B.index e 11
        cluster = Cluster (fromIntegral (le e 20 2) `shiftL` 16 .|. fromIntegral (le e 26 2))

isDirectory :: DirEntry -> Bool
isDirectory e = entryAttributes e .&. 0x10 /= 0 && entryName e `notElem` [".          ", "..         "]

readDirectory :: Card -> Cluster -> IO ([Cluster], [DirEntry])
readDirectory card start = do
  clusters <- chain card start 4096
  entries <- parseEntries <$> readClusters card clusters
  pure (clusters, entries)

-- | A file's clusters and its bytes, trimmed to the directory size.
readFileBytes :: Card -> DirEntry -> IO ([Cluster], B.ByteString)
readFileBytes card e
  | entrySize e == 0 = pure ([], B.empty)
  | otherwise = do
      let clusterBytes = volClusterSectors (cardVolume card) * 512
          expected = fromIntegral ((entrySize e + clusterBytes - 1) `div` clusterBytes)
      clusters <- chain card (entryCluster e) (expected + 1)
      require (length clusters == expected) (C.unpack (entryName e) ++ " chain length differs from its size")
      bytes <- B.take (fromIntegral (entrySize e)) <$> readClusters card clusters
      pure (clusters, bytes)

data Folder = Folder { folderName :: B.ByteString, folderExtents :: [Extent], folderEntries :: [DirEntry] }

data CardView = CardView { viewVolume :: Volume, viewCard :: Card, viewDcimExtents :: [Extent], viewFolders :: [Folder] }

walkCard :: Word64 -> SectorReader -> IO CardView
walkCard sectors reader = do
  first <- reader (Sector 0) 1
  (origin, capacity, boot) <- if fat32BootMarker first then pure (Sector 0, sectors, first) else do
    (origin, filesystem) <- either (harness . ("card partition: " ++)) pure (parseBootPartition sectors first)
    boot <- reader origin 1
    pure (origin, filesystem, boot)
  volume <- either (harness . ("card boot sector: " ++)) pure (parseVolume origin capacity boot)
  cache <- newIORef Map.empty
  let card = Card reader volume cache
  (_, root) <- readDirectory card (volRootCluster volume)
  dcim <- maybe (harness "card root has no DCIM directory") pure (find (\e -> entryName e == "DCIM       " && isDirectory e) root)
  (dcimClusters, dcimEntries) <- readDirectory card (entryCluster dcim)
  folders <- forM (filter isDirectory dcimEntries) $ \e -> do
    (clusters, entries) <- readDirectory card (entryCluster e)
    pure (Folder (entryName e) (extentsOf volume clusters) entries)
  pure (CardView volume card (extentsOf volume dcimClusters) folders)

viewValue :: CardView -> Value
viewValue view = object
  [ "volume" .= volumeValue (viewVolume view)
  , "dcim_extents" .= map extentValue (viewDcimExtents view)
  , "folders" .= [ object ["name" .= C.unpack (folderName f), "extents" .= map extentValue (folderExtents f), "entries" .= map entryValue (folderEntries f)]
                 | f <- viewFolders view ] ]

data Target = Target { targetFolder :: [Extent], targetFile :: [Extent], targetBytes :: B.ByteString }

-- | Requires the inserted copy to hold the verified JPEG and returns where it lives.
verifyFixture :: CardView -> IO (Target, Value)
verifyFixture view = do
  folder <- maybe (harness "card has no DCIM/963_FUJI") pure (find ((== fixtureFolder) . folderName) (viewFolders view))
  entry <- maybe (harness "963_FUJI has no DSCF3095.JPG") pure (find ((== fixtureName) . entryName) (folderEntries folder))
  require (entrySize entry == fixtureBytes) "DSCF3095.JPG size differs from the verified fixture"
  (clusters, bytes) <- readFileBytes (viewCard view) entry
  require (digest bytes == fixtureSha) ("media-read DSCF3095.JPG SHA-256 " ++ digestText (digest bytes) ++ " differs from the verified fixture")
  let extents = extentsOf (viewVolume view) clusters
  pure (Target (folderExtents folder) extents bytes, object
    [ "entry" .= entryValue entry, "extents" .= map extentValue extents, "sha256" .= digestText (digest bytes)
    , "soi" .= (B.take 2 bytes == "\xff\xd8"), "eoi" .= (B.drop (B.length bytes - 2) bytes == "\xff\xd9") ])

data InspectionPhase = BeforeRoute | AfterPlayback | AfterCapture deriving (Eq)

inspectionLabel :: InspectionPhase -> T.Text
inspectionLabel BeforeRoute = "media-inspection-before"
inspectionLabel _ = "media-inspection-after"

inspectCard :: Word64 -> Maybe StartupJournalPlan -> FilePath -> FilePath -> InspectionPhase -> Bridge -> Journal -> (CardView -> IO a) -> IO a
inspectCard card plan original directory phase bridge journal consume = withBinaryFile original ReadMode $ \input -> do
  (before, _) <- mediaState bridge
  total <- newIORef (0 :: Word64)
  reports <- newIORef []
  matches <- newIORef True
  let excluded = maybe [] (\journalPlan -> [journalSlotA journalPlan, journalSlotB journalPlan]) plan
      reader (Sector first) count = do
        used <- readIORef total
        require (used + fromIntegral count <= 262144) "card inspection exceeds its 128 MiB read budget"
        writeIORef total (used + fromIntegral count)
        B.concat <$> forM (takeWhile (< count) (iterate (+ maxMediaRead) 0)) (\offset -> do
          let n = min maxMediaRead (count - offset)
              at = toInteger first + toInteger offset
          require (at <= toInteger (maxBound :: Word32)) "card inspection sector address wraps"
          extent <- either harness pure (MI.sectorExtent (fromIntegral card) (fromInteger at) n)
          actual <- readSectors bridge (Sector (fromInteger at)) n
          forM_ (MI.extentOutside excluded extent) $ \piece -> do
            let skip = fromIntegral (MI.extentFirst piece - fromInteger at) * 512
                bytes = MI.extentByteCount piece
            hSeek input AbsoluteSeek (MI.extentByteOffset piece)
            expected <- B.hGet input bytes
            comparison <- either harness pure (MI.inspect piece expected (B.take bytes (B.drop skip actual)))
            modifyIORef' matches (&& MI.inspectionMatches comparison)
            report <- evaluate (force (MI.inspectionValue comparison))
            modifyIORef' reports (report :)
          pure actual)
  result <- walkCard card reader >>= consume
  (after, _) <- mediaState bridge
  comparisons <- reverse <$> readIORef reports
  allMatch <- readIORef matches
  sectors <- readIORef total
  let unchanged = before == after
      report = object
        [ "scope" .= ("actual inserted-card sectors versus immutable original file, including allocation slack" :: T.Text)
        , "sectors_read" .= sectors, "read_budget_sectors" .= (262144 :: Int)
        , "journal_extents_excluded" .= [object ["first" .= MI.extentFirst e, "sectors" .= MI.extentSectors e] | e <- excluded]
        , "all_sectors_match_original" .= allMatch, "media_state_unchanged" .= unchanged
        , "media_state_before" .= Object before, "media_state_after" .= Object after
        , "reads" .= comparisons ]
  let label = inspectionLabel phase
  writeJson (directory </> (T.unpack label ++ ".json")) report
  note journal label report
  require unchanged "read-only card inspection changed the SD host state"
  require (phase == AfterCapture || allMatch) "inserted-card sectors differ from the original fixture"
  pure result

-- SD host state -------------------------------------------------------------------------------

data SdCommand = SdCommand { sdIndex :: Word32, sdArgument :: Word32, sdQuantity :: Word32 } deriving (Eq)

data SdState = SdState
  { sdCompleted :: Word64
  , sdAccepted :: Word64
  , sdDirty :: Word64
  , sdSectors :: Word64
  , sdProtected :: Maybe Bool
  , sdPresent :: Maybe Bool
  , sdHistory :: [SdCommand]
  }

parseSd :: Fields -> Either String SdState
parseSd fields = do
  completed <- need "completed"
  accepted <- need "accepted_writes"
  dirty <- need "dirty_sectors"
  sectors <- need "sectors"
  history <- case KM.lookup "history" fields of
    Just (Array items) -> mapM entry (toList items)
    _ -> Left "media-state lacks history"
  Right (SdState completed accepted dirty sectors (num "write_protected" fields) (num "present" fields) history)
  where
    need field = maybe (Left ("media-state lacks " ++ K.toString field)) Right (num field fields)
    entry (Object o) = maybe (Left "media-state history entry") Right
      (SdCommand <$> num "command" o <*> num "argument" o <*> num "quantity" o)
    entry _ = Left "media-state history entry is not an object"

mediaState :: Bridge -> IO (Fields, SdState)
mediaState bridge = do
  fields <- call bridge (command "media-state" [])
  state <- either harness pure (parseSd fields)
  pure (fields, state)

-- | Commands completed since `before`, newest last, and how many fell outside the 32-entry history.
completedSince :: SdState -> SdState -> ([SdCommand], Word64)
completedSince before now =
  let delta = sdCompleted now - sdCompleted before
      kept = fromIntegral (min delta (fromIntegral (length (sdHistory now))))
  in (drop (length (sdHistory now) - kept) (sdHistory now), delta - fromIntegral kept)

commandSectors :: SdCommand -> Word64
commandSectors c = max 1 ((fromIntegral (sdQuantity c) + 511) `div` 512)

-- | The first sector of each record of eight sectors, written by one or more commands in a row. Nothing if one is not whole.
recordStarts :: [SdCommand] -> Maybe [Word32]
recordStarts [] = Just []
recordStarts (first : rest) = go (commandSectors first) rest
  where
    start = sdArgument first
    go 8 after = (start :) <$> recordStarts after
    go written (next : after) | written < 8, fromIntegral (sdArgument next) == fromIntegral start + written = go (written + commandSectors next) after
    go _ _ = Nothing

touches :: [Extent] -> SdCommand -> Bool
touches extents c = any overlap extents
  where
    first = fromIntegral (sdArgument c) :: Word64
    end = first + commandSectors c
    overlap (Extent (Sector f) n) = first < fromIntegral f + fromIntegral n && fromIntegral f < end

sdCommandValue :: Int -> SdCommand -> Value
sdCommandValue window c = object
  ["window" .= window, "command" .= sdIndex c, "argument" .= sdArgument c, "quantity" .= sdQuantity c]

isRead, isWrite :: SdCommand -> Bool
isRead = (== 18) . sdIndex
isWrite = (== 25) . sdIndex

-- Guest memory cells --------------------------------------------------------------------------

data Cell = Cell { cellName :: T.Text, cellAddress :: Word32, cellWidth :: Int, cellSource :: T.Text }

-- | DRAM-physical cells; uncached 0x4xxxxxxx aliases are given at their physical address.
cells :: [Cell]
cells =
  [ Cell "ui_consumer_state" 0x01467778 2 "reports/full-system-emulation.md:492"
  , Cell "modal_4a_state" 0x0146761c 2 "reports/af-observation-plan.md:73"
  , Cell "shooting_mode" 0x00956838 4 "emulation/Xm1ViewerInputsE2E.hs:236-250"
  , Cell "ui_mode_current" 0x009500ec 4 "reports/service-shoot-feasibility.md:127"
  , Cell "ui_mode_previous" 0x009500f0 4 "reports/service-shoot-feasibility.md:127"
  , Cell "ui_mode_pending" 0x009500f8 4 "reports/service-shoot-feasibility.md:127"
  , Cell "ui_mode_request" 0x00950100 4 "reports/service-shoot-feasibility.md:127"
  , Cell "ui_mode_transition" 0x00950110 1 "reports/service-shoot-feasibility.md:127"
  , Cell "media_status" 0x00918af8 4 "reports/cardless-capture-feasibility.md:37"
  , Cell "cached_warning" 0x00950114 4 "reports/cardless-capture-feasibility.md:38"
  , Cell "active_warnings" 0x00950118 4 "reports/cardless-capture-feasibility.md:38"
  , Cell "warning_bitset" 0x00950138 8 "reports/af-observation-plan.md:77"
  , Cell "sd_status_flags" 0x009738c4 4 "reports/cardless-capture-feasibility.md:35"
  , Cell "pending_replay" 0x00951fc4 1 "reports/cardless-capture-feasibility.md:266-270"
  , Cell "lens_word_0" 0x009504d4 4 "reports/autofocus-static-map.md:51"
  , Cell "lens_word_1" 0x00950508 4 "reports/autofocus-static-map.md:51"
  , Cell "image_pool_selector" 0x015480d4 4 "reports/cardless-capture-feasibility.md:447"
  , Cell "save_wait_word" 0x0154d970 4 "reports/cardless-capture-feasibility.md:474"
  , Cell "reccont_states" 0x01545858 0xae "reports/af-observation-plan.md:122-134"
  , Cell "modal_94_event" 0x014677a0 2 "reports/classic-chrome-icon.md:133"
  , Cell "modal_94_state" 0x01467644 2 "reports/classic-chrome-icon.md:133"
  , Cell "retained_header" 0x009c281c 16 "reports/adjustment-and-service-interfaces.md:171 (0x409c281c)"
  , Cell "last_frame_name" 0x009c2904 64 "reports/srecord-route.md:21 (0x409c2904)"
  , Cell "decode_params" 0x014c5888 0x28 "private-data/analysis/x-m1-1.50/af/functions/00d99714.c, 0065a58c.c"
  , Cell "playback_decode_job" 0x014eae2c 0x50 "private-data/analysis/x-m1-1.50/af/functions/01220294.c, 0122013c.c"
  , Cell "playback_file_io" 0x014eaca8 0x30 "private-data/analysis/x-m1-1.50/af/functions/01220314.c, 01220378.c"
  , Cell "property_1b1" 0x00956844 4 "af/functions/0063386c.c, 00c595f4.c"
  , Cell "property_13a" 0x00956974 4 "af/functions/00634690.c, 00c595f4.c"
  , Cell "mailbox_divert_71" 0x00950848 8 "af/functions/00d1740c.c"
  , Cell "request_206_result" 0x00954d68 4 "af/functions/00db415c.c"
  , Cell "modal_1f_state" 0x014675c6 2 "bfb028 state cell 0x01467588+0x1f*2"
  , Cell "modal_100_state" 0x01467650 2 "bfb028 state cell 0x01467588+100*2"
  , Cell "completion_selector" 0x00951548 8 "af/functions/00d27c7c.c, 00c6ce48.c (0x0095154c)"
  , Cell "reccont_rows" 0x01545790 0xc0 "af/functions/00df74ec.c (row cell 0x01545790+m*2)"
  , Cell "reccont_message" 0x01526a78 0x20 "af/functions/00dfefe4.c, 00dd5d8c.c"
  , Cell "reccont_request" 0x0152c774 0x70 "af/functions/00dd5d8c.c, 00e1ce74.c, 00e35204.c"
  , Cell "reccont_query" 0x0152a884 0x0c "af/functions/00dd6820.c"
  , Cell "image_input_channels" 0x009431f8 0x60 "af/functions/00663040.c"
  , Cell "raw_stream" 0x01698a50 0xf0 "af/functions/00edb630.c, 00ee0f4c.c, 00ed84cc.c (mode +0x04, client +0x08, descriptor +0x24)"
  , Cell "raw_stream_ready" 0x01698b4c 4 "af/functions/00ed84cc.c, 00edbad4.c"
  , Cell "raw_image_input_handle" 0x016994f8 4 "af/functions/00edb630.c:134"
  , Cell "raw_window_flags" 0x01699698 4 "af/functions/00ee71a0.c:12"
  , Cell "raw_window_rect" 0x016996b8 8 "af/functions/00ee71a0.c:12, 0065f51c.c"
  , Cell "raw_width_base" 0x01699848 2 "af/functions/0065f8bc.c caller 0x00ee740c"
  , Cell "raw_line_36_gate" 0x0089f6e0 1 "af/functions/00664c28.c"
  , Cell "raw_client_queue" 0x016f0aa4 4 "af/functions/00fe9580.c, 00fe9024.c:17"
  , Cell "reccont_class" 0x0152bd5c 4 "af/functions/00ddb3ac.c, 00dfa144.c"
  ]

type CellValues = Map.Map T.Text B.ByteString

readCells :: Bridge -> IO CellValues
readCells bridge = Map.fromList <$> forM cells (\cell -> do
  reply <- call bridge (command "read-memory" ["address" .= cellAddress cell, "count" .= cellWidth cell])
  bytes <- either (harness . ("read-memory: " ++)) pure (maybe (Left "missing bytes") decodeHex (textAt "bytes" reply))
  require (B.length bytes == cellWidth cell) "read-memory returned a different length"
  pure (cellName cell, bytes))

cellWord :: CellValues -> T.Text -> Maybe Word64
cellWord values name = do
  bytes <- Map.lookup name values
  if B.length bytes <= 8 then Just (le bytes 0 (B.length bytes)) else Nothing

cellsValue :: CellValues -> Value
cellsValue values = object
  [ K.fromText (cellName cell) .= object
      (["address" .= hex32 (cellAddress cell), "bytes" .= maybe "" hexBytes bytes, "source" .= cellSource cell]
        ++ ["value" .= w | Just w <- [cellWord values (cellName cell)]])
  | cell <- cells, let bytes = Map.lookup (cellName cell) values ]

-- Trace sites ---------------------------------------------------------------------------------

data Site = Site { siteAddress :: Word32, siteLabel :: T.Text, siteSource :: T.Text }

-- | Decode-engine sites shared with live-view develop job 4; they do not count as route activity.
developSites :: [Site]
developSites =
  [ Site 0x00d9882c "decode-request" "private-data/analysis/x-m1-1.50/af/functions/00d9882c.c"
  , Site 0x00d99714 "decode-submit" "private-data/analysis/x-m1-1.50/af/functions/00d99714.c"
  , Site 0x0065a58c "decode-program" "private-data/analysis/x-m1-1.50/af/functions/0065a58c.c"
  , Site 0x0065a548 "fff63-start" "reports/full-system-emulation.md:496"
  , Site 0x00d99570 "fff63-irq-handler" "reports/full-system-emulation.md:496" ]

commonSites :: [Site]
commonSites =
  [ Site 0x00c09d24 "input-consumer" "reports/full-system-emulation.md:492"
  , Site 0x00d350c4 "ui-mode-request" "private-data/analysis/x-m1-1.50/af/functions/00d350c4.c"
  , Site 0x00d1ba2c "ui-mode-3-to-4-setup" "private-data/analysis/x-m1-1.50/af/functions/00d3c3b4.c"
  , Site 0x00d28fe4 "ui-mode-4-to-3-setup" "private-data/analysis/x-m1-1.50/af/functions/00d3c3b4.c"
  , Site 0x0071c648 "file-open" "reports/af-observe-instruments-150.md:167"
  , Site 0x0071c6fc "file-read" "E-FILE-ABI-150"
  , Site 0x0071c75c "file-write" "reports/cardless-capture-feasibility.md:475"
  , Site 0x0071c7bc "file-close" "reports/cardless-capture-feasibility.md:475"
  , Site 0x00d1d464 "warning-select-entry" "reports/af-observation-plan.md:76-77"
  , Site 0x00d3bb18 "warning-select" "reports/af-observation-plan.md:77"
  , Site 0x00d3b64c "warning-present" "reports/af-observation-plan.md:77"
  , Site 0x00d39410 "indicator-request" "reports/af-observation-plan.md:79"
  , Site 0x006a4d84 "indicator-driver" "reports/af-observation-plan.md:79"
  ] ++ developSites

playSites :: [Site]
playSites =
  [ Site 0x00d0ad8c "play-mode-redecision" "private-data/analysis/x-m1-1.50/af/functions/00d0ad8c.c"
  , Site 0x01220294 "playback-decode-request" "private-data/analysis/x-m1-1.50/af/functions/01220294.c"
  , Site 0x011c2ecc "exif-parser-init" "reports/adjustment-and-service-interfaces.md:187"
  , Site 0x011c36f8 "exif-parser" "reports/adjustment-and-service-interfaces.md:187"
  , Site 0x01118a00 "playback-info" "reports/adjustment-and-service-interfaces.md:187" ]

shutterSites :: [Site]
shutterSites =
  [ Site 0x006a2f94 "s1-irq" "emulation/Xm1HalfPressE2E.hs:120"
  , Site 0x006a2f80 "s2-irq" "af/functions/006a2f80.c; GPIO0.3 IRQ11"
  , Site 0x00c58c38 "s1-action" "reports/af-observation-plan.md:73"
  , Site 0x00d24e34 "admission-predicate" "reports/af-observation-plan.md:74"
  , Site 0x00c58ccc "admission-result" "reports/af-observation-plan.md:74"
  , Site 0x00d19324 "media-predicate" "reports/af-observation-plan.md:75"
  , Site 0x00c58d60 "admission-refusal" "reports/af-observation-plan.md:74"
  , Site 0x00c59578 "s2-state-4-warmup" "reports/af-observation-plan.md:87"
  , Site 0x00c595f4 "s2-state-6-capture" "reports/af-observation-plan.md:87"
  , Site 0x00d24b58 "s2-precapture" "reports/af-observation-plan.md:87"
  , Site 0x00c58fc4 "s2-ordinary-action" "reports/cardless-capture-feasibility.md:465"
  , Site 0x00df48dc "af-request" "reports/autofocus-static-map.md:47"
  , Site 0x00e531ac "codec-setup" "reports/cardless-capture-feasibility.md:455"
  , Site 0x011d4a20 "codec-start" "reports/cardless-capture-feasibility.md:455"
  , Site 0x0065adbc "fff62-start" "private-data/analysis/x-m1-1.50/af/functions/0065adbc.c"
  , Site 0x0070fbfc "dcf-advance" "reports/af-observe-instruments-150.md:167"
  , Site 0x00716324 "dcf-allocate" "reports/af-observation-plan.md:171"
  , Site 0x00ea0934 "save-dispatch" "reports/cardless-capture-feasibility.md:467"
  , Site 0x00e99d4c "save-frame" "reports/cardless-capture-feasibility.md:467"
  , Site 0x00e518c0 "save-descriptor" "reports/cardless-capture-feasibility.md:467"
  , Site 0x011d5600 "storage-machine-a" "reports/cardless-capture-feasibility.md:475"
  , Site 0x011d5688 "storage-machine-b" "reports/cardless-capture-feasibility.md:475"
  , Site 0x00df7cd8 "completion-route" "reports/cardless-capture-feasibility.md:491"
  , Site 0x00d1350c "request-206" "af/functions/00d1350c.c"
  , Site 0x00d27c7c "ui-837-816" "af/functions/00d27c7c.c"
  , Site 0x00c2feb4 "modal-1f-837" "id5 0x00ce02b4 slot 45; modal 0x1f state 1 event 0x1a"
  , Site 0x00c30c54 "modal-1f-816" "id5 0x00ce02b4 slot 98; modal 0x1f state 1 event 0x30"
  , Site 0x00c6c938 "modal-4a-97-state-6" "id5 cell 0x00cf00a8 slot 0x00d01c84"
  , Site 0x00c6ce48 "modal-4a-97-state-8" "id5 cell 0x00cf00b0 slot 0x00d01c8c"
  , Site 0x00c6ce54 "modal-4a-97-state-8-return" "id5.dis 0x00c6ce50 bl 0x00c12aac; r0 is its return"
  , Site 0x00e1dc9c "reccont-15-command-19-state-5" "id5 machine 0x15 row 4 state 5"
  , Site 0x00e1dcf4 "reccont-15-df2378-call" "id5.dis 0x00e1dcf4 bl 0x00df2378; r0 r1 r2 are its arguments"
  , Site 0x00e1dcf8 "reccont-15-df2378-result" "id5.dis 0x00e1dcf8 cmp r0,#0x7e; r0 is the 0x00df2378 result"
  , Site 0x00ddb914 "reccont-4d-completion-inputs" "id5.dis 0x00ddb914 bl 0x00dd68b8; r0 machine-0x14 result, r1 machine-0x12 result"
  , Site 0x00dcb6c0 "ui-notification-post" "af/functions/00e1dc9c.c, 00e1c758.c; r0 is the UI id"
  , Site 0x00edb630 "raw-stream-start" "af/functions/00edb630.c; r0 param_1, r2 configuration, r3 client"
  , Site 0x00ed84cc "raw-stream-callback" "af/functions/00ed84cc.c"
  , Site 0x00ed8d20 "raw-stream-stop" "af/functions/00ed8d20.c"
  , Site 0x00ee0e50 "raw-stream-clear" "af/functions/00ee0e50.c"
  , Site 0x00fe9580 "raw-client-post" "af/functions/00fe9580.c; r0 is the message id"
  , Site 0x00dfeff8 "reccont-4e-message" "id5.dis 0x00dfeff4 ldrh r3,[0x01526a78]; r3 is the message id"
  , Site 0x00dd5d8c "reccont-15-command" "af/functions/00dd5d8c.c, 00dfacd8.c; r0 is the command"
  , Site 0x00e1ce74 "reccont-15-command-1a" "id5 machine 0x15 row 3 state 0"
  , Site 0x00e1d3cc "reccont-15-command-19-idle" "id5 machine 0x15 row 4 state 0; returns 1"
  , Site 0x00e1d3e4 "reccont-15-command-19" "id5 machine 0x15 row 4 state 1"
  , Site 0x00df384c "reccont-submit" "af/functions/00e1d3e4.c, 00e1ce74.c; r0 is the operation"
  , Site 0x00e360ec "reccont-4e-state-6-completion" "id5 machine 0x4e row 12 state 6"
  , Site 0x00e36208 "reccont-4e-state-9-completion" "id5 machine 0x4e row 12 state 9"
  , Site 0x00e36218 "reccont-4e-state-9-query" "id5.dis 0x00e36214 bl 0x00dd6820; r0 is its return"
  , Site 0x00e1e5e0 "reccont-201-start" "reports/cardless-capture-feasibility.md:290"
  , Site 0x00e1eaf4 "reccont-816-publisher" "reports/cardless-capture-feasibility.md:290"
  , Site 0x00663040 "image-input-channel-open" "af/functions/00663040.c; r0 channel, r1 callback"
  , Site 0x00d9f348 "raw-open-call" "id5 A32 ebe30f3c ->00663040"
  , Site 0x00d9f34c "raw-open-result" "id5 A32 cmp r0,0; return from00663040"
  , Site 0x00663174 "image-input-register-irq-call" "id4.dis; BL 0064e918, r0 descriptor r1 handler r2 handle output"
  , Site 0x00663178 "image-input-register-irq-result" "id4.dis; r0 is 0064e918 result"
  , Site 0x00663198 "image-input-channel-2-inhibition" "id4.dis; r3 is 0089f6e0 at registration"
  , Site 0x006631bc "image-input-channel-2-enable-call" "id4.dis; BL 00664760 with channel,1,1"
  , Site 0x006631f8 "image-input-channel-open-result" "id4.dis; r0 is 00663040 result"
  , Site 0x00dd4474 "recorder-service-callback" "af/functions/00dd4474.c; event103 ->1354, event114 ->1351"
  , Site 0x00e1557c "machine-14-event-1354-state-2" "id5 matrix e3f8e8; transition bytefd ->state3"
  , Site 0x00e71a54 "recorder-service-alternate-103" "af/functions/00e71a54.c"
  , Site 0x00e7d6f0 "recorder-service-103-producer" "af/functions/00e7d6f0.c"
  , Site 0x00e7e2ec "recorder-service-action-94" "af/functions/00e7e2ec.c"
  , Site 0x00e74954 "recorder-service-103-predicate" "af/functions/00e74954.c"
  , Site 0x00e843d4 "recorder-service-action" "af/functions/00e843d4.c; r0 context r1 action"
  , Site 0x00e85378 "recorder-service-scan" "af/functions/00e85378.c; table e8a5bc"
  ] ++ imageInputStoreSites ++
  [ Site 0x00664c28 "image-input-line-36" "id4 0x007c2d28/0x007c2d3c; descriptor 0x27 line 36"
  , Site 0x00664c80 "image-input-line-37" "id4 0x007c2d28/0x007c2d3c; descriptor 0x28 line 37"
  , Site 0x00664cd8 "image-input-line-38" "id4 0x007c2d28/0x007c2d3c; descriptor 0x29 line 38" ]

-- | `str r2, [r3]` instructions whose r3 is an image-input register; at entry r2 is the value.
imageInputStoreSites :: [Site]
imageInputStoreSites =
  [ Site a ("image-input-store-" <> T.pack (drop 2 (hex32 a))) s
  | (a, s) <-
      [ (0x006639bc, "id4.dis 0x0066382c channel-2/3 programming")
      , (0x00663a4c, "id4.dis 0x0066382c channel-2/3 programming")
      , (0x00663a88, "id4.dis 0x0066382c channel-2/3 programming")
      , (0x00663abc, "id4.dis 0x0066382c channel-2/3 programming")
      , (0x0065f724, "id4.dis 0x0065f51c window +0x14")
      , (0x0065f790, "id4.dis 0x0065f51c window +0x18")
      , (0x0065f954, "id4.dis 0x0065f8bc width +0x24")
      , (0x0065e380, "id4.dis 0x0065e2c4 route +0x004")
      , (0x0066484c, "id4.dis 0x00664760 interrupt enable")
      , (0x00664968, "id4.dis 0x00664760 interrupt enable")
      , (0x00664a3c, "id4.dis 0x00664760 interrupt enable") ] ]

isImageInputStore :: Hit -> Bool
isImageInputStore hit = "image-input-store-" `T.isPrefixOf` hitLabel hit

routeSites :: Route -> [Site]
routeSites PlayRoute = commonSites ++ playSites
routeSites ShutterContactRoute = commonSites ++ shutterSites
routeSites ShutterSequenceRoute = commonSites ++ shutterSites

-- | X-M1 1.50 image4/image5 bindings from emulation/README.md at def5d89 and the pinned lz/*.dis.
captureContinuationSites :: [Site]
captureContinuationSites =
  [ Site 0x00ef9064 "capture-request" "image5 ef9064; r0 request callback, r1-r3 request arguments"
  , Site 0x00ef9130 "capture-operation-7-post" "image5 eb000257 BL ef9a94; r1 payload, r2=0x3c"
  , Site 0x00ef9a94 "frontend-post" "image5 ef9a94; r0 operation, r1 payload, r2 length"
  , Site 0x00ef9ae0 "frontend-enqueue-call" "image5 ebe0ad55 BL 72503c; r0=0x2b, r1 descriptor12"
  , Site 0x00ef9ae4 "frontend-enqueue-result" "image5 e24bd00c; r0 enqueue result, zero success"
  , Site 0x00f01bf8 "frontend-receive-result" "image5 e3500000; r0 queue-0x2b receive result"
  , Site 0x00f01c40 "frontend-receiver-dispatch" "image5 ebffebd0 BL efcb88; r0 operation, message0169d374"
  , Site 0x00efca6c "frontend-selector-entry" "image5 efca6c; r0 selector, r1/r2 action arguments"
  , Site 0x00efcaf0 "frontend-selector-state-row" "image5 eb012850 BL f46c38; r0 selector, r1 state, r2 row"
  , Site 0x00efcb20 "frontend-action-invoke" "image5 e12fff33 BLX r3; r3 action pointer, r0/r1 arguments"
  , Site 0x00efcb24 "frontend-action-result" "image5 e1a04000; r0 selected action result"
  , Site 0x00f023e4 "capture-root-state-4" "image5 root operation7 state4 action; emulation/README.md def5d89"
  , Site 0x00f02430 "capture-selector-b-result" "image5 e3500001; r0 efe584(0xab,context) result"
  , Site 0x00f037c8 "capture-selector-3-e9" "image5 selector3 evente9 state0; request byte0169d508"
  , Site 0x00f0ba44 "capture-frontend-start" "image5 selector12 event103 state0; context016b7510"
  , Site 0x00f29160 "capture-queue30-request" "image5 f29160 calls1039dd4 with callback f2907c"
  , Site 0x01039dd4 "capture-queue30-api" "image5 1039dd4; r0/r1 args, r2 callback; 4007 payload12"
  , Site 0x01039e18 "capture-queue30-enqueue-call" "image5 ebdbac87 BL72503c; r0=0x30, r1 descriptor12"
  , Site 0x01039e1c "capture-queue30-enqueue-result" "image5 e3500000; r0 enqueue result, zero success"
  , Site 0x01028b4c "capture-queue30-received" "image5 e1d5c0b4; queue30 header016fea2c"
  , Site 0x01028bc4 "capture-queue30-dispatch" "image5 e12fff33 BLX r3; selected receiver action"
  , Site 0x0102957c "capture-queue30-callback-a" "image5 e12fff33 BLX r3; pointer016fe9d4, r0=0"
  , Site 0x0102fd20 "capture-queue30-callback-b" "image5 e12fff33 BLX r3; pointer016fe9d4, r0=0"
  , Site 0x010300a4 "capture-queue30-callback-c" "image5 e12fff33 BLX r3; pointer016fe9d4, r0=0"
  , Site 0x01030284 "capture-queue30-callback-d" "image5 e12fff33 BLX r3; pointer016fe9d4, r0=0"
  , Site 0x01030310 "capture-queue30-callback-e" "image5 e12fff33 BLX r3; pointer016fe9d4, r0=0"
  , Site 0x00f2907c "capture-queue30-callback-entry" "image5 f2907c; r0 callback result; posts operation83"
  , Site 0x00f0bafc "capture-frontend-83" "image5 selector12 event83 state1; emulation/README.md def5d89"
  , Site 0x00f0bb80 "capture-controller-selector-call" "image5 BL f00094; event106 selects selector16"
  , Site 0x00f0c0dc "capture-controller-preparation" "image5 selector16 event106 state0"
  , Site 0x00f2d8b0 "capture-controller-parameters" "image5 f2d8b0 builds capture parameters0x98"
  , Site 0x00f2dce8 "capture-controller-api-call" "image5 BL feac00; six callbacks and parameters"
  , Site 0x00feac00 "capture-controller-api" "image5 feac00; 3f49 payload0xb0"
  , Site 0x00fe95bc "capture-imgdc-enqueue-call" "image5 ebdcee9e BL72503c; r1 descriptor12, queue016f0aa4"
  , Site 0x00fe95c0 "capture-imgdc-enqueue-result" "image5 e24bd00c; r0 enqueue result, zero success"
  , Site 0x00fe8ac4 "capture-imgdc-receiver" "image5 fe8ac4; message016f0aa8"
  , Site 0x0100297c "capture-controller-event" "image5 100297c; r0 event, state016f83ac"
  , Site 0x01000860 "capture-controller-install" "image5 1000860 copies parameters and six callbacks"
  , Site 0x00ffe610 "capture-timing-subscribe-call" "image5 ebdd0aeb BL7411c4; selector1, callback ffe654"
  , Site 0x00ffe614 "capture-timing-subscribe-result" "image5 e8bd8800; r0 subscription result, handle016f83c4"
  , Site 0x00740f0c "capture-timing-irq41" "image4 selector1 tag2b IRQ41 handler; emulation/README.md def5d89"
  , Site 0x00740f64 "capture-timing-callback-invoke" "image4 e12fff33 BLX r3; subscriber pointer"
  , Site 0x00ffe654 "capture-timing-subscriber" "image5 ffe654 calls fe96a8"
  , Site 0x00fe96a8 "capture-timing-post" "image5 fe96a8 posts3f00 through fe9580"
  , Site 0x00664e90 "capture-timing-ack-store" "image4 664e90; timing acknowledge store operands"
  , Site 0x00665074 "capture-timing-config-store" "image4 665074; timing configuration store operands"
  , Site 0x0100231c "capture-controller-state-4-tick" "image5 state4 event3f00 counter/target handler"
  , Site 0x01002708 "capture-controller-callback-invoke" "image5 e12fff33 BLX r3; pointer016f8308, r0=0, r1 result"
  , Site 0x00f2c9c4 "capture-controller-callback-5e" "image5 f2c9c4 posts operation5e, not receipt137e"
  , Site 0x01001ed0 "capture-controller-state-5-tick" "image5 state5 event3f00 increments016f8419"
  , Site 0x00edbdd8 "capture-raw-gate-release-wrapper" "image5 edbdd8 calls006651c8"
  , Site 0x006651c8 "capture-raw-gate-release" "image4 6651c8 clears0089f6e0, acknowledges2/3, enables2"
  , Site 0x00efae7c "capture-request-callback-invoke" "image5 e12fff33 BLX r3; request callback r3, result r0"
  , Site 0x00e7f9ec "capture-receipt-callback-a" "image5 e7f9ec; r0 result; zero arm sends137e"
  , Site 0x00e6efd4 "capture-receipt-callback-b" "image5 e6efd4; r0 result; zero arm sends137e"
  , Site 0x00e6f100 "capture-receipt-callback-c" "image5 e6f100; r0 result; zero arm sends137e"
  , Site 0x00e6c444 "capture-receipt-callback-d" "image5 e6c444; r0 result; zero arm sends137e"
  , Site 0x00e7fca0 "capture-receipt-enqueue-a" "image5 ebe294e5 BL72503c; r1 descriptor12, payload4"
  , Site 0x00e7fca4 "capture-receipt-result-a" "image5 e3500000; r0 enqueue result, zero success"
  , Site 0x00e6f0e0 "capture-receipt-enqueue-b" "image5 ebe2d7d5 BL72503c; r1 descriptor12, payload4"
  , Site 0x00e6f0e4 "capture-receipt-result-b" "image5 e3500000; r0 enqueue result, zero success"
  , Site 0x00e6f260 "capture-receipt-enqueue-c" "image5 ebe2d775 BL72503c; r1 descriptor12, payload4"
  , Site 0x00e6f264 "capture-receipt-result-c" "image5 e3500000; r0 enqueue result, zero success"
  , Site 0x00e6c490 "capture-receipt-enqueue-d" "image5 ebe2e2e9 BL72503c; r1 descriptor12, payload4"
  , Site 0x00e6c494 "capture-receipt-result-d" "image5 e3500000; r0 enqueue result, zero success"
  , Site 0x00e8659c "capture-receipt-dispatch" "image5 entry; r0 caller descriptor, before copy to015ad430"
  , Site 0x00e869b8 "capture-receipt-propagate-bit-3" "image5 ebffbb04 BL e755d0; r1=3"
  , Site 0x00e869cc "capture-receipt-propagate-bit-1" "image5 ebffbaff BL e755d0; r1=1"
  , Site 0x00e86a1c "capture-receipt-set-bit-3" "image5 eb00a91f BL eb0ea0; r1=3"
  , Site 0x00e86a30 "capture-receipt-set-bit-1" "image5 eb00a91a BL eb0ea0; r1=1"
  ]

secondFilterSites :: [Site]
secondFilterSites =
  [ Site 0x00da426c "second-filter-descriptor" "image5 A32 e92d48f0; descriptor r0 before prologue"
  , Site 0x00da4300 "second-filter-selector-call" "image5 A32 ebe3937c BL 006890f8; selector pointee r3"
  , Site 0x00689114 "second-filter-selector-read" "image4 A32 e50b3008; r3 is the existing selector read result"
  , Site 0x00689140 "second-filter-selector-store" "image4 A32 e5832000; proposed selector store r2 to [r3]"
  , Site 0x00da4308 "second-filter-operand-call" "image5 A32 ebe39439 BL 006893f4; operand pointee r0"
  , Site 0x00689444 "second-filter-low10" "image4 A32 e6ff3073; r3 is the final loaded P+12 word"
  , Site 0x00689468 "second-filter-low13" "image4 A32 e6ff3073; r3 is the final loaded P+8 word"
  , Site 0x00689490 "second-filter-store" "image4 A32 e5832000; proposed strict store r2 to [r3]"
  ]

secondFilterSaveSites :: [Site]
secondFilterSaveSites =
  [ Site 0x0070f790 "dcf-prefix-mode" dcf
  , Site 0x0070f840 "dcf-name-check" dcf
  , Site 0x0070faa0 "dcf-frame-number-apply" dcf
  , Site 0x0070fb68 "dcf-selected-group" dcf
  , Site 0x0071141c "dcf-number-after-close" dcf
  , Site 0x007159f8 "dcf-pair-read" dcf
  , Site 0x00715a2c "dcf-pair-write" dcf
  , Site 0x00716184 "dcf-folder-create" dcf
  , Site 0x011db098 "exif-header" exif
  , Site 0x011db188 "exif-finish" exif
  , Site 0x011c170c "exif-primary-directory" exif
  , Site 0x011c17cc "exif-exif-directory" exif
  , Site 0x011c19c8 "exif-maker-directory" exif
  , Site 0x011c1b30 "exif-gps-directory" exif
  , Site 0x011cf990 "exif-filtered-directory" exif
  , Site 0x011d5aac "storage-machine-open" "reports/save-file-machine.md"
  , Site 0x00da46ac "still-geometry-request" "image5 e92d49f8; request r0"
  , Site 0x00da46e0 "still-request-copy" "image5 ebca7ba5; runtime+0x20, request, 240 bytes"
  , Site 0x00da4768 "still-register-single" "image5 ebe2a86a; descriptor 0x36, callback, handle output"
  , Site 0x00da476c "still-register-single-result" "image5 e3500000; subscription result"
  , Site 0x00da47ac "still-register-first" "image5 ebe2a859; descriptor 0x36, callback, handle output"
  , Site 0x00da47ec "still-register-second" "image5 ebe2a849; descriptor 0x37, callback, handle output"
  , Site 0x00da482c "still-register-third" "image5 ebe2a839; descriptor 0x38, callback, handle output"
  , Site 0x00e64910 "still-mode-call" "image5 ebfcf7fe; mode index from caller"
  , Site 0x00da2944 "still-runtime-mode" "image5 e3530001; runtime+0x18 loaded after scheduler call"
  , Site 0x00da2974 "still-runtime-alternate" "image5 13a03001; r3 from runtime+0xe8 before normalization"
  , Site 0x00da295c "still-start-centered" "image5 ebe34772; source 0x40 path"
  , Site 0x00da2978 "still-start-call" "image5 ebe3476b BL 0067472c; r0-r3 select the transform source"
  , Site 0x006747dc "still-start-program" "image4 e5832000 STR r2,[r3]; full-word source programming"
  , Site 0x00674838 "still-start-update" "image4 e5832000 STR r2,[r3]; source 0x80 read-modify-write"
  , Site 0x00da2630 "still-mode-completion" "image5 e92d4870; non-0x80 source geometry subscriber"
  ] ++ map (\(pc, label) -> Site pc label "image4 e5832000; r2 word, r3 register address") stillStores
  where
    dcf = "reports/capture-save-path.md"
    exif = "replacement/exif_writer/plain-overlay-unit.json"
    stillStores =
      [ (0x00674968, "still-store-mode")
      , (0x00674cec, "still-store-raw-bounds")
      , (0x00674e10, "still-store-raw-address")
      , (0x00674e20, "still-store-raw-pitch")
      , (0x00674fa0, "still-store-color-address")
      , (0x00674fb0, "still-store-color-pitch")
      , (0x006750a8, "still-store-writeback-address")
      , (0x006750b8, "still-store-writeback-pitch")
      , (0x006752b0, "still-store-color-window")
      , (0x00675660, "still-store-writeback-window")
      ]

captureObservationSites :: Route -> CaptureObservation -> [Site]
captureObservationSites _ NoCaptureObservation = []
captureObservationSites route observation = routeSites route ++ captureContinuationSites
  ++ case observation of
    SecondFilterObservation -> secondFilterSites
    SecondFilterSaveObservation -> secondFilterSites ++ secondFilterSaveSites
    _ -> []

siteValue :: Site -> Value
siteValue site = object
  [ "address" .= hex32 (siteAddress site), "label" .= siteLabel site, "source" .= siteSource site ]

captureObservationValue :: Route -> CaptureObservation -> Value
captureObservationValue route observation = object
  [ "mode" .= captureObservationName observation
  , "sites" .= map siteValue (captureObservationSites route observation)
  , "second_filter_scope" .= (case observation of
      SecondFilterObservation -> object
        [ "scope" .= ("X-M1 1.50 source-bound preexecution operands and RAM pointers; not a device law or successful capture" :: T.Text)
        , "contemporaneous_selector_state" .= ("unknown" :: T.Text)
        , "contemporaneous_routing_state" .= ("unknown" :: T.Text)
        , "pointer_lifetime_causal_closure" .= ("unknown" :: T.Text) ]
      _ -> Null)
  ]

data Hit = Hit { hitLabel :: T.Text, hitRegisters :: [Maybe Word32], hitInstructions :: Maybe Integer, hitRaw :: Value }
  deriving (Generic)
instance NFData Hit

hitR :: Int -> Hit -> Maybe Word32
hitR index hit = case drop index (hitRegisters hit) of
  r : _ -> r
  [] -> Nothing

hitR0 :: Hit -> Maybe Word32
hitR0 = hitR 0

parseHit :: Value -> Maybe Hit
parseHit value@(Object o) = do
  site <- textAt "site" o
  let register name = objectAt "registers" o >>= textAt name >>= parseHex32
  pure (Hit site (map register ["r0", "r1", "r2", "r3"]) (num "instructions" o) value)
parseHit _ = Nothing

-- | The highest `from` sent to trace-hits since the session started or capture observation began.
-- The RAM-push bridge drops hits below it and refuses a lower `from`.
newtype TraceHitFloor = TraceHitFloor Int

-- | The hit count and the hits from index `from` on; `from` becomes the session's floor.
traceHits :: Bridge -> Observed -> Int -> IO (Int, [Hit])
traceHits bridge observed from = do
  TraceHitFloor floor' <- readIORef (obsHitFloor observed)
  require (from >= floor') ("trace-hits from " ++ show from ++ " precedes the acknowledged floor " ++ show floor')
  reply <- call bridge (command "trace-hits" ["from" .= from])
  writeIORef (obsHitFloor observed) (TraceHitFloor from)
  count <- maybe (harness "trace-hits lacks count") pure (num "count" reply)
  hits <- case KM.lookup "hits" reply of
    Just (Array items) -> pure (mapMaybe parseHit (toList items))
    _ -> harness "trace-hits lacks hits"
  pure (count, hits)

-- | The hit count and the hits from the session's floor on, without moving the floor.
traceHitsAtFloor :: Bridge -> Observed -> IO (Int, [Hit])
traceHitsAtFloor bridge observed = do
  TraceHitFloor floor' <- readIORef (obsHitFloor observed)
  traceHits bridge observed floor'

data CaptureProgress = CaptureProgress
  { captureCoverage :: CS.Coverage
  , captureLastPage :: Maybe CS.Page
  , captureCursor :: CS.Cursor
  , capturePagesComplete :: Bool
  }

modifyCaptureProgress :: Observed -> (CaptureProgress -> CaptureProgress) -> IO ()
modifyCaptureProgress observed update = modifyIORef' (obsCapture observed) (fmap update)

captureIncomplete :: CaptureProgress -> Bool
captureIncomplete progress = not (capturePagesComplete progress) || CS.coverageIncomplete (captureCoverage progress)

captureProgressValue :: CaptureProgress -> Value
captureProgressValue progress = case CS.coverageValue (captureCoverage progress) of
  Object coverage -> Object (KM.fromList
    [ "metadata_collected" .= isJust (captureLastPage progress)
    , "incomplete" .= captureIncomplete progress
    , "total" .= fmap CS.pageTotal (captureLastPage progress)
    , "captured" .= fmap CS.pageCaptured (captureLastPage progress)
    , "pending" .= (if capturePagesComplete progress then Just (0 :: Word64) else Nothing)
    , "last_page_pending" .= fmap CS.pagePending (captureLastPage progress)
    , "last_page_through_instructions" .= fmap CS.pageThrough (captureLastPage progress)
    , "dropped" .= fmap CS.pageDropped (captureLastPage progress)
    , "first_instructions" .= (captureLastPage progress >>= CS.pageFirst)
    , "last_instructions" .= (captureLastPage progress >>= CS.pageLast)
    , "sites" .= fmap (map CS.siteValue . CS.pageSites) (captureLastPage progress) ] <> coverage)
  _ -> Null

captureObservationHits :: Bridge -> Journal -> Observed -> IO Bool
captureObservationHits bridge journal observed = do
  previous <- readIORef (obsCapture observed) >>= maybe (harness "capture was not begun") pure
  let previousTotal = maybe 0 CS.pageTotal (captureLastPage previous)
      go = do
        progress <- readIORef (obsCapture observed) >>= maybe (harness "capture was not begun") pure
        reply <- call bridge (CS.hitsRequest (captureCursor progress))
        page <- CS.journalPage journal (captureCursor progress) (Object reply)
        coverage <- either harness pure (CS.collectBoundary page (captureCoverage progress))
        metadata <- evaluate (CS.pageMetadata page)
        modifyCaptureProgress observed (\p -> p { captureCoverage = coverage, captureLastPage = Just metadata })
        unless (null (CS.pageHits page)) $ do
          ack <- call bridge (CS.ackRequest (CS.pageNext page))
          either harness pure (CS.validateAck (CS.pageNext page)
            (CS.pagePending page - fromIntegral (length (CS.pageHits page))) (Object ack))
        let hits = [Hit (CS.eventLabel hit) (map Just (CS.eventRegisters hit))
                      (Just (toInteger (CS.instructionValue (CS.eventInstructions hit)))) Null
                   | hit <- CS.pageHits page]
        foldCaptureHits observed hits
        let complete = null hits && CS.pagePending page == 0 && CS.pageBoundaryComplete page
        modifyCaptureProgress observed (\p -> p
          { captureCoverage = coverage, captureLastPage = Just metadata
          , captureCursor = CS.pageNext page, capturePagesComplete = complete })
        if complete then do
          modifyIORef' (obsLedger observed) $ \ledger ->
            let totals = Map.fromList [(CS.siteLabel s, toInteger (CS.siteTotal s)) | s <- CS.pageSites metadata]
            in force ledger { ledgerCounts = Map.union (Map.unionWith (+) totals (ledgerBeforePress ledger)) (ledgerCounts ledger) }
          collected <- readIORef (obsCapture observed)
          note journal "capture-observation-interval" (maybe Null captureProgressValue collected)
          pure (CS.pageTotal page > previousTotal || CS.pageIncomplete page)
        else do
          require (not (null hits)) "capture boundary remains incomplete without collectable detail"
          go
  modifyCaptureProgress observed (\p -> p { capturePagesComplete = False })
  go

captureAdvance :: Bridge -> Journal -> Observed -> CS.Operation -> Value -> IO Fields
captureAdvance bridge journal observed operation input = do
  progress <- readIORef (obsCapture observed) >>= maybe (harness "capture was not begun") pure
  coverage <- either harness pure (CS.openInterval operation (captureCoverage progress))
  modifyCaptureProgress observed (\p -> p { captureCoverage = coverage, capturePagesComplete = False })
  let advance request = do
        reply <- call bridge request
        progressReply <- either harness pure (CS.parseAdvance operation (Object reply))
        current <- readIORef (obsCapture observed) >>= maybe (harness "capture was not begun") pure
        validated <- either harness pure (CS.validateAdvance progressReply (captureCoverage current))
        modifyCaptureProgress observed (\p -> p { captureCoverage = validated })
        note journal "capture-observation-progress" (Object reply)
        _ <- captureObservationHits bridge journal observed
        collected <- readIORef (obsCapture observed) >>= maybe (harness "capture was not begun") pure
        require (fmap CS.pageThrough (captureLastPage collected) == Just (CS.advanceInstructions progressReply))
          "capture collection changed the guest instruction count"
        case CS.advanceState progressReply of
          CS.Completed -> pure reply
          CS.DrainRequired -> do
            require (captureCursor collected > captureCursor current)
              "capture drain-required response has no pending event detail"
            advance CS.resumeRequest
  advance input

-- | Existing verdict samples retain registers and instruction counts; event RAM remains in the page journal.
foldCaptureHits :: Observed -> [Hit] -> IO ()
foldCaptureHits observed fullHits = do
  ledger <- readIORef (obsLedger observed)
  let (ledger', kept) = absorb ledger fullHits
      evidenceLabels =
        [ "admission-result", "image-input-channel-open", "raw-stream-start", "raw-open-call", "raw-open-result"
        , "image-input-register-irq-call", "image-input-register-irq-result", "image-input-channel-2-inhibition"
        , "image-input-channel-2-enable-call", "raw-client-post", "ui-notification-post", "reccont-15-df2378-call"
        , "reccont-15-df2378-result", "reccont-4d-completion-inputs", "reccont-4e-message", "reccont-15-command"
        , "reccont-submit", "reccont-4e-state-9-query", "modal-4a-97-state-8-return", "file-read" ]
  evaluatedLedger <- evaluate (force ledger')
  writeIORef (obsLedger observed) evaluatedLedger
  compactHits <- forM (filter ((`elem` evidenceLabels) . hitLabel) kept) $ \hit -> do
    let label = hitLabel hit
        registers = hitRegisters hit
        at = hitInstructions hit
        compact = object ["site" .= label, "registers" .= registers, "instructions" .= at]
    evaluate (rnf (label, registers, at, compact) `seq` Hit label registers at compact)
  appendKeptHits (obsHits observed) compactHits

appendKeptHits :: IORef [Hit] -> [Hit] -> IO ()
appendKeptHits _ [] = pure ()
appendKeptHits ref hits = do
  previous <- readIORef ref
  combined <- evaluate (force (previous ++ hits))
  writeIORef ref combined

hitsAt :: T.Text -> [Hit] -> [Hit]
hitsAt label = filter ((== label) . hitLabel)

-- | Sites that recur once per live-view develop pass or per RAW stream frame.
periodicLabels :: [T.Text]
periodicLabels = map siteLabel developSites ++ map siteLabel imageInputStoreSites
  ++ ["image-input-line-36", "image-input-line-37", "image-input-line-38", "raw-stream-callback", "raw-client-post"]

-- | Route-site entries other than periodic ones; FIXED_SITES hits are excluded.
routeActivity :: Route -> Hit -> Bool
routeActivity route hit = hitLabel hit `elem` map siteLabel (routeSites route) && hitLabel hit `notElem` periodicLabels

-- | Hits kept per label; every hit is still counted and folded into the register file.
hitCap :: Int
hitCap = 64

-- | Image-input values from the latest traced store per offset, with the aggregate instruction count at that store.
-- Untraced stores and device-side register changes are absent.
type TracedConfiguration = Map.Map Word32 (Word32, Integer)

imageInputBase :: Word32
imageInputBase = 0xfff10000

-- | The traced configuration as of a line-36 handler entry.
data Line36 = Line36 { line36Instructions :: Integer, line36Configuration :: TracedConfiguration }
  deriving (Generic)
instance NFData Line36

data TracePhase = BeforePress | AfterPress

data TraceLedger = TraceLedger
  { ledgerCounts :: Map.Map T.Text Integer
  , ledgerBeforePress :: Map.Map T.Text Integer
  , ledgerConfiguration :: TracedConfiguration
  , ledgerFirstLine36 :: Maybe Line36
  , ledgerLastLine36 :: Maybe Line36
  }
  deriving (Generic)
instance NFData TraceLedger

emptyLedger :: TraceLedger
emptyLedger = TraceLedger Map.empty Map.empty Map.empty Nothing Nothing

-- | Hits of a label since the press; the cap applies to these.
sincePress :: TraceLedger -> T.Text -> Integer
sincePress ledger label = Map.findWithDefault 0 label (ledgerCounts ledger) - Map.findWithDefault 0 label (ledgerBeforePress ledger)

-- | Folds one window's hits in order; returns the ledger and the hits kept from this window.
absorb :: TraceLedger -> [Hit] -> (TraceLedger, [Hit])
absorb start hits =
  let (ledger, reversed) = foldl' step (start, []) hits
  in (ledger, reverse reversed)
  where
    step (ledger, kept) hit =
      let label = hitLabel hit
          seen = sincePress ledger label
          instructions = fromMaybe 0 (hitInstructions hit)
          registers = case (isImageInputStore hit, hitR 2 hit, hitR 3 hit) of
            (True, Just value, Just address) | address >= imageInputBase && address < imageInputBase + 0x400 ->
              Map.insert (address - imageInputBase) (value, instructions) (ledgerConfiguration ledger)
            _ -> ledgerConfiguration ledger
          line36 = Line36 instructions registers
          isLine36 = label == "image-input-line-36"
          ledger' = ledger
            { ledgerCounts = Map.insertWith (+) label 1 (ledgerCounts ledger)
            , ledgerConfiguration = registers
            , ledgerFirstLine36 = if isLine36 && isNothing (ledgerFirstLine36 ledger) then Just line36 else ledgerFirstLine36 ledger
            , ledgerLastLine36 = if isLine36 then Just line36 else ledgerLastLine36 ledger }
      in (ledger', if seen < fromIntegral hitCap then hit : kept else kept)

tracedConfigurationValue :: TracedConfiguration -> Value
tracedConfigurationValue file = object
  [ K.fromString (hex32 offset) .= object ["value" .= hex32 value, "instructions" .= at] | (offset, (value, at)) <- Map.toList file ]

-- Route ---------------------------------------------------------------------------------------

data Shot = Shot { shotSha :: T.Text, shotValue :: Value }

capture :: Bridge -> T.Text -> IO Shot
capture bridge label = do
  reply <- call bridge (command "capture" ["label" .= label])
  sha <- maybe (harness "capture lacks sha256") pure (textAt "sha256" reply)
  pure (Shot sha (Object reply))

menuOf :: Fields -> Maybe (Word32, Word32, Word32)
menuOf reply = do
  menu <- objectAt "menu" reply
  (,,) <$> num "menu_id" menu <*> num "setting_id" menu <*> num "cursor" menu

key :: Bridge -> T.Text -> IO Fields
key bridge name = call bridge (command "key" ["key" .= name])

-- | SHOOT WITHOUT LENS ON through ordinary MENU keys, the stock route of
-- emulation/Xm1HalfPressE2E.hs prepareNoLens: shooting-menu row 20, setting 0xa3, ON cursor 0.
shootWithoutLens :: Bridge -> IO [Value]
shootWithoutLens bridge = do
  opened <- key bridge "ok"
  rows <- seek (64 :: Int) [opened] opened
  submenu <- key bridge "right"
  require (fmap (\(_, s, _) -> s) (menuOf submenu) == Just 0xa3) "stock navigation did not open SHOOT WITHOUT LENS (setting 0xa3)"
  selected <- key bridge "up"
  require (fmap (\(_, _, c) -> c) (menuOf selected) == Just 0) "stock navigation did not select SHOOT WITHOUT LENS ON"
  committed <- key bridge "ok"
  closed <- key bridge "back"
  pure (map Object (rows ++ [submenu, selected, committed, closed]))
  where
    seek remaining history current = case menuOf current of
      Just (_, _, 20) -> pure (reverse history)
      _ -> do
        require (remaining > 0) "stock navigation did not reach shooting-menu row 20"
        next <- key bridge "down"
        seek (remaining - 1) (next : history) next

data Observed = Observed
  { obsPressReply :: IORef (Maybe Fields)
  , obsCommands :: IORef [(Int, SdCommand)]
  , obsLost :: IORef Word64
  , obsHits :: IORef [Hit]
  , obsCellsBefore :: IORef (Maybe CellValues)
  , obsCellsAfterPress :: IORef (Maybe CellValues)
  , obsCellsFinal :: IORef (Maybe CellValues)
  , obsSdBefore :: IORef (Maybe SdState)
  , obsSdFinal :: IORef (Maybe SdState)
  , obsShotBefore :: IORef (Maybe Shot)
  , obsShotFinal :: IORef (Maybe Shot)
  , obsTarget :: IORef (Maybe Target)
  , obsTargetAfter :: IORef (Maybe Bool)
  , obsNewFiles :: IORef [NewFile]
  , obsStop :: IORef (Maybe String)
  , obsPrePressStable :: IORef (Maybe Bool)
  , obsDecode :: IORef (Maybe (Bool, Value))
  , obsLedger :: IORef TraceLedger
  , obsRaw :: IORef (Maybe (Maybe Bool, Value))
  , obsBeforeHits :: IORef [Hit]
  -- | The bridge hit index the next trace-hits request starts from, once the before-press hits are folded.
  , obsHitIndex :: IORef (Maybe Int)
  -- | Bridge hits read from emulator-session.json after the bridge left its command loop.
  , obsRecovered :: IORef (Maybe Int)
  , obsCapture :: IORef (Maybe CaptureProgress)
  , obsDecodePending :: IORef (Maybe DecodeJob)
  , obsDecodeJobs :: IORef [(Bool, Value)]
  , obsDecodeCopy :: IORef (Maybe (PD.SourceCopy, Value))
  , obsDecodeReleases :: IORef [DecodeRelease]
  , obsJpegActive :: IORef Bool
  , obsJpegCursor :: IORef PJ.Cursor
  , obsJpegBatch :: IORef Int
  , obsHitFloor :: IORef TraceHitFloor
  , obsJournalSlots :: IORef (Maybe (Digest, Digest))
  }

data NewFile = NewFile { newJpeg :: Bool, newValue :: Value }

newObserved :: IO Observed
newObserved = Observed <$> newIORef Nothing <*> newIORef [] <*> newIORef 0 <*> newIORef [] <*> newIORef Nothing
  <*> newIORef Nothing <*> newIORef Nothing <*> newIORef Nothing <*> newIORef Nothing <*> newIORef Nothing
  <*> newIORef Nothing <*> newIORef Nothing <*> newIORef Nothing <*> newIORef [] <*> newIORef Nothing <*> newIORef Nothing
  <*> newIORef Nothing <*> newIORef emptyLedger <*> newIORef Nothing <*> newIORef [] <*> newIORef Nothing <*> newIORef Nothing
  <*> newIORef Nothing
  <*> newIORef Nothing <*> newIORef []
  <*> newIORef Nothing
  <*> newIORef []
  <*> newIORef False <*> newIORef PJ.initialCursor <*> newIORef 0
  <*> newIORef (TraceHitFloor 0) <*> newIORef Nothing

-- | Folds hits into the ledger and returns their journal record; after the press, kept hits also feed the verdict.
foldHits :: Observed -> TracePhase -> [Hit] -> IO Value
foldHits observed phase hits = do
  ledger <- readIORef (obsLedger observed)
  let (ledger', kept) = absorb ledger hits
      counts = Map.fromListWith (+) [(hitLabel hit, 1 :: Int) | hit <- hits]
  evaluatedLedger <- evaluate (force ledger')
  case phase of
    BeforePress -> do
      writeIORef (obsLedger observed) evaluatedLedger { ledgerBeforePress = ledgerCounts evaluatedLedger }
      appendKeptHits (obsBeforeHits observed) kept
    AfterPress -> do
      writeIORef (obsLedger observed) evaluatedLedger
      appendKeptHits (obsHits observed) kept
  pure (object [ "trace_hits_kept" .= map hitRaw kept, "trace_hit_counts" .= counts
               , "trace_hits_over_cap" .= (length hits - length kept) ])

ledgerValue :: TraceLedger -> Value
ledgerValue ledger = object
  [ "counts" .= ledgerCounts ledger, "counts_before_press" .= ledgerBeforePress ledger
  , "traced_configuration" .= tracedConfigurationValue (ledgerConfiguration ledger)
  , "first_line_36" .= fmap line36Value (ledgerFirstLine36 ledger)
  , "last_line_36" .= fmap line36Value (ledgerLastLine36 ledger) ]
  where line36Value l = object ["instructions" .= line36Instructions l, "traced_configuration" .= tracedConfigurationValue (line36Configuration l)]

physicalAddress :: Word32 -> Word32
physicalAddress = PD.physical


readGuest :: Bridge -> Word32 -> Int -> IO B.ByteString
readGuest bridge address count = do
  let physical = physicalAddress address
  require (count > 0 && count <= 8192 * 8192 * 2 && toInteger physical + toInteger count <= 0x20000000)
    "guest read exceeds observation bound or physical DRAM"
  B.concat <$> mapM (\offset -> readMemory bridge (physical + fromIntegral offset) (min 4096 (count-offset))) [0,4096..count-1]

readDecodeRange :: Bridge -> PD.ByteRange -> IO B.ByteString
readDecodeRange bridge range = readGuest bridge (PD.rangeAddress range) (PD.rangeCount range)

data DecodeJob
  = DecodeStarted PD.Snapshot B.ByteString Value (Maybe PJ.Status)
  | DecodeSampled PD.Snapshot PD.Snapshot Value Value PJ.Status
  | DecodeHandback PD.CompletionBinding

data DecodeRelease = DecodeRelease { releaseHolds :: Bool, releaseValue :: Value }
data DecodePause = PreviewCopyPause | StartDecodePause | StatusPause | EndpointPause | ReleasePause
data PlaybackPause = DecodeBoundary DecodePause | PendingReset
data TraceBoundary = TraceReady | TraceReset | TraceStopped | TraceDone

traceBoundaryName :: TraceBoundary -> String
traceBoundaryName boundary = case boundary of
  TraceReady -> "ready"
  TraceReset -> "reset"
  TraceStopped -> "stop"
  TraceDone -> "done"

jpegResetPause :: T.Text
jpegResetPause = "jpeg-reset-pending"

decodePause :: T.Text -> Either String PlaybackPause
decodePause label
  | label == jpegResetPause = Right PendingReset
  | otherwise = DecodeBoundary <$> case label of
      "jpeg-preview-copy" -> Right PreviewCopyPause
      "jpeg-start-store" -> Right StartDecodePause
      "jpeg-status-loaded" -> Right StatusPause
      "jpeg-endpoint-loaded" -> Right EndpointPause
      "jpeg-request-released" -> Right ReleasePause
      "jpeg-request-cancelled" -> Right ReleasePause
      _ -> Left "unexpected trace pause in playback"

decodeObservationSites :: Maybe PO.Package -> [Site]
decodeObservationSites owned =
  [ Site (entry PC.JpegStatusAck) "jpeg-status-loaded" "ordinary status ACK entry after accepted status read"
  , Site 0x0121fec8 "jpeg-endpoint-loaded" "pinned playback_complete_jpeg_first after request handback"
  , Site (entry PC.JpegStart) "jpeg-start-store" "ordinary JPEG start entry before device write"
  , Site 0x011d3e9c "jpeg-preview-copy" "X-M1 1.50 plain image: EOI-trimmed final memcpy r0,r1,r2"
  , Site (released PC.PlaybackJpegFinishRequest 0x01220254) "jpeg-request-released" "return from channel9 release before the finish flag store"
  , Site (released PC.PlaybackJpegCancelRequest 0x01220288) "jpeg-request-cancelled" "return from channel9 release in the cancellation consumer" ]
  where
    entry service = case [lo | (kind,lo,_) <- PO.deviceServices owned, kind == service] of
      [lo] -> lo
      _ -> error "validated JPEG service missing"
    released kind stock = case owned of
      Just package | PO.qualificationScope package == PO.JpegLifecycle ->
        maybe (error "validated owned release observation missing") id (PO.releasedObservation package kind)
      _ -> stock

jpegBatch :: FilePath -> Bridge -> Journal -> Observed -> Maybe PO.Package -> Bool -> IO PJ.Batch
jpegBatch directory bridge journal observed owned active = do
  reply <- call bridge (command (if active then "jpeg-observation-drain" else "jpeg-observation-end") [])
  unless active (writeIORef (obsJpegActive observed) False)
  index <- readIORef (obsJpegBatch observed)
  require (index < 4096) "JPEG observation drain count exceeds bound"
  createDirectoryIfMissing True (directory </> "decode")
  let path = "decode" </> ("bus-" ++ show index ++ ".json")
  writeJson (directory </> path) (Object reply)
  modifyIORef' (obsJpegBatch observed) (+1)
  note journal "jpeg-bus-batch" (object ["path" .= path, "active" .= active, "omitted" .= KM.lookup "omitted" reply])
  batch <- either harness pure (PJ.parseBatch (PO.deviceServices owned) active (Object reply))
  cursor <- readIORef (obsJpegCursor observed)
  next <- either harness pure (PJ.acceptBatch cursor batch)
  writeIORef (obsJpegCursor observed) next
  pure batch

checkCompletionCaller :: Bridge -> Journal -> Maybe PO.Package -> IO ()
checkCompletionCaller bridge journal owned = do
  case owned of
    Just package | PO.qualificationScope package `elem` [PO.JpegConsumers, PO.JpegLifecycle] -> checkOwnedGuest bridge journal package
    _ -> do
      callback <- readGuest bridge 0x0121fec8 88
      require (digestText (digest callback) == "62ed3b398b8c37d6bbce5ea41b4a8bfa3b088f33f5ab647a12a52770ec38ec23")
        "retained completion callback differs from pinned bytes"
  case owned of
    Just package | PO.qualificationScope package == PO.JpegLifecycle -> pure ()
    _ -> do
      configure <- readGuest bridge 0x01220004 160
      require (digestText (digest configure) == "3d54e6d19f94ef87bdd4911e0887498e27fefc2ea2435f1fc7b889a04f1aeac1")
        "retained completion binding caller differs from pinned bytes"

newtype PlaybackPauseId = PlaybackPauseId Word64

playbackAdvance :: FilePath -> Bridge -> Journal -> Observed -> Target -> Maybe PO.Package -> Maybe (TraceBoundary -> IO ()) -> Value -> IO Fields
playbackAdvance directory bridge journal observed target owned telemetry request = call bridge request >>= continue
  where
    continue reply
      | textAt "state" reply /= Just "trace-paused" = pure reply
      | otherwise = do
          PlaybackPauseId pauseId <- case num "pause_id" reply of
            Just value | value > 0 -> pure (PlaybackPauseId value)
            _ -> harness "trace pause lacks its monotonic identity"
          note journal "playback-pause" (Object reply)
          (_, hits) <- traceHitsAtFloor bridge observed
          hit <- maybe (harness "trace pause lacks its event") pure (case reverse hits of h:_ -> Just h; [] -> Nothing)
          require (case hitRaw hit of Object o -> num "core" o == Just (0 :: Int); _ -> False) "decode pause is not on the primary CPU"
          paused <- either harness pure (decodePause (hitLabel hit))
          case paused of
            PendingReset -> maybe (harness "unexpected JPEG reset snapshot") ($ TraceReset) telemetry
            DecodeBoundary boundary -> sampleDecode boundary hit
          call bridge (command "trace-resume" ["pause_id" .= pauseId]) >>= continue
    sampleDecode paused hit = do
          bus <- jpegBatch directory bridge journal observed owned True
          case paused of
            PreviewCopyPause -> do
              either harness pure (PJ.emptyBatch bus)
              previous <- readIORef (obsDecodeCopy observed)
              active <- readIORef (obsDecodePending observed)
              require (isNothing previous && isNothing active) "preview copy is ambiguous with a pending copy or decode"
              destination <- maybe (harness "preview copy lacks destination") pure (hitR 0 hit)
              source <- maybe (harness "preview copy lacks source") pure (hitR 1 hit)
              count <- maybe (harness "preview copy lacks count") pure (hitR 2 hit)
              require (count > 0 && count <= 16*1024*1024
                && toInteger (physicalAddress destination) + toInteger count + 4096 <= 0x20000000
                && toInteger (physicalAddress source) + toInteger count <= 0x20000000) "preview copy range exceeds physical or input bounds"
              copied <- readGuest bridge source (fromIntegral count)
              beforeTail <- readGuest bridge (physicalAddress destination + count) 4096
              prepared <- either harness pure (PD.sourceCopy destination copied beforeTail)
              let provenance = object ["event" .= hitRaw hit, "copied_bytes" .= count
                    , "copied_sha256" .= digestText (digest copied), "pre_copy_tail" .= hexBytes beforeTail]
              writeIORef (obsDecodeCopy observed) (Just (prepared, provenance))
              note journal "decode-source-copy" provenance
            StartDecodePause -> do
              previous <- readIORef (obsDecodePending observed)
              require (isNothing previous) "a decode was reprogrammed before its observed completion"
              params <- readGuest bridge 0x014c5888 0x78
              programmedBus <- either harness pure (PJ.programming bus)
              registers <- either harness pure (PJ.programmedBytes programmedBus (fromIntegral (le params 0x24 4)))
              callbackBinding <- readGuest bridge 0x014eae78 8
              require (le callbackBinding 0 4 == 0x0121fec8 && le callbackBinding 4 4 == 0x0121ff20)
                "request completion callback publication differs"
              template <- either harness pure (PD.snapshot [params, registers, B.empty, B.empty])
              range <- either harness pure (PD.sourceRange template)
              source <- readDecodeRange bridge range
              sampledStart <- either harness pure (PD.snapshot [params, registers, source, B.empty])
              copied <- readIORef (obsDecodeCopy observed)
              let started = maybe sampledStart (\(prepared, _) -> PD.withSourceCopy prepared sampledStart) copied
              writeIORef (obsDecodeCopy observed) Nothing
              _ <- either harness pure (PD.outputRange started)
              let provenance = object ["event" .= hitRaw hit, "parameters" .= hexBytes params
                    , "programmed_store_operands" .= hexBytes registers, "source_sha256" .= digestText (digest source)
                    , "source_bytes" .= B.length source, "construction" .= maybe Null snd copied
                    , "register_transactions" .= PJ.programmingValue programmedBus]
              writeIORef (obsDecodePending observed) (Just (DecodeStarted started registers provenance Nothing))
              note journal "decode-programmed" provenance
            StatusPause -> do
              pending <- readIORef (obsDecodePending observed)
              (started, registers, programmed, previousStatus) <- case pending of
                Just (DecodeStarted s r p previous) -> pure (s,r,p,previous)
                _ -> harness "status read has no uniquely observed programmed job"
              status <- either harness pure (maybe (PJ.startedStatus bus) (\previous -> PJ.followingStatus previous bus) previousStatus)
              if not (PJ.statusCompletion status) then do
                writeIORef (obsDecodePending observed) (Just (DecodeStarted started registers programmed (Just status)))
                note journal "decode-noncompletion-irq" (object ["event" .= hitRaw hit, "status" .= PJ.statusValue status])
              else do
                params <- readGuest bridge 0x014c5888 0x78
                range <- either harness pure (PD.sourceRange started)
                source <- readDecodeRange bridge range
                extent <- either harness pure (PD.outputRange started)
                output <- readDecodeRange bridge extent
                completed <- either harness pure (PD.snapshot [params, registers, source, output])
                jobs <- readIORef (obsDecodeJobs observed)
                require (length jobs < 64) "decode completion count exceeds observation bound"
                createDirectoryIfMissing True (directory </> "decode")
                let base = directory </> "decode" </> show (length jobs)
                    provenance = object ["event" .= hitRaw hit, "parameters" .= hexBytes params, "status" .= PJ.statusValue status
                      , "source_sha256" .= digestText (digest source), "source_bytes" .= B.length source
                      , "output_sha256" .= digestText (digest output), "output_bytes" .= B.length output]
                B.writeFile (base ++ "-source.bin") source
                B.writeFile (base ++ "-output.bin") output
                writeIORef (obsDecodePending observed) (Just (DecodeSampled started completed programmed provenance status))
                note journal "decode-output-sampled" provenance
            EndpointPause -> do
              pending <- readIORef (obsDecodePending observed)
              (started, sampled, programmed, completed, status) <- case pending of
                Just (DecodeSampled a b p c s) -> pure (a,b,p,c,s)
                _ -> harness "endpoint has no sampled completion from the same job"
              measured <- either harness pure (PJ.completion status bus)
              checkCompletionCaller bridge journal owned
              callbackBinding <- readGuest bridge 0x014eae78 8
              require (le callbackBinding 0 4 == 0x0121fec8 && le callbackBinding 4 4 == 0x0121ff20)
                "completion callback publication changed before handback"
              let endpoint = PJ.endpointValue measured
                  outputEvent = PD.OutputEvent (PJ.outputEventValue measured)
              binding <- either harness pure (PD.completionBinding (PD.withEndpoint endpoint sampled) outputEvent)
              requestBytes <- readDecodeRange bridge (PD.completionRequestRange binding)
              handback <- either harness pure (PD.inspectHandback binding requestBytes)
              let comparison = PD.inspect (targetBytes target) started (PD.withEndpoint endpoint sampled)
                  receipt = object ["programmed" .= programmed, "completed" .= completed, "endpoint_event" .= hitRaw hit
                    , "device_completion" .= PJ.completionValue measured, "request_handback" .= handback
                    , "comparison" .= either (object . pure . ("refusal" .=)) id comparison]
              modifyIORef' (obsDecodeJobs observed) (++ [(either (const False) (const True) comparison, receipt)])
              writeIORef (obsDecodePending observed) (Just (DecodeHandback binding))
              allJobs <- readIORef (obsDecodeJobs observed)
              writeIORef (obsDecode observed) (Just (all fst allJobs, toJSON (map snd allJobs)))
              note journal "decode-completed" receipt
            ReleasePause -> do
              either harness pure (PJ.released bus)
              pending <- readIORef (obsDecodePending observed)
              binding <- case pending of
                Just (DecodeHandback expected) -> pure expected
                _ -> harness "release has no uniquely completed decode request"
              shared <- readGuest bridge 0x014c56f0 0x210
              requestBytes <- readDecodeRange bridge (PD.completionRequestRange binding)
              let checked = PD.inspectRelease binding shared requestBytes
                  receipt = object ["event" .= hitRaw hit
                    , "completion" .= either (object . pure . ("refusal" .=)) id checked
                    , "request_bytes" .= hexBytes requestBytes, "driver_bytes" .= hexBytes shared]
              modifyIORef' (obsDecodeReleases observed) (++ [DecodeRelease (either (const False) (const True) checked) receipt])
              writeIORef (obsDecodePending observed) Nothing
              note journal "decode-released" receipt

data RawGeometry = RawGeometry
  { rgDestination :: Word32, rgLeft :: Int, rgTop :: Int, rgWidth :: Int, rgHeight :: Int
  , rgPacked12 :: Bool, rgFormat :: Word32, rgRowBytes :: Int, rgPitch :: Int }

-- | FujiMod channel-2 window, packing, format, destination and stride.
rawGeometry :: TracedConfiguration -> Either String RawGeometry
rawGeometry file = do
  let get offset = maybe (Left ("register " ++ hex32 offset ++ " is unavailable")) (Right . fst) (Map.lookup offset file)
  r004 <- get 0x004
  r014 <- get 0x014
  r018 <- get 0x018
  r024 <- get 0x024
  r354 <- get 0x354
  r358 <- get 0x358
  r360 <- get 0x360
  let packed = r004 .&. 0x10000 /= 0
      format = r354 `shiftR` 20 .&. 7
      width = fromIntegral (r024 .&. 0x3fff)
      rowBytes w = if packed then w * 3 `div` 2 else w * 2
      alignment = (if packed then 4 else 1) `shiftL` fromIntegral (format + 3)
      padded = (width + alignment - 1) `div` alignment * alignment
  unless (r004 .&. 2 == 0) (Left "0x004 bit 1 selects a transport outside the modeled one")
  unless (format `elem` [3, 4]) (Left ("channel-2 format " ++ show format ++ " is outside the modeled 3 and 4"))
  unless (width > 0 && even width) (Left "channel-2 width is zero or odd")
  Right (RawGeometry r358 (fromIntegral (r014 `shiftR` 16 .&. 0x3fff)) (fromIntegral (r018 `shiftR` 16 .&. 0x3fff))
    width (fromIntegral (r018 .&. 0x3fff) + 1) packed format (rowBytes width) (rowBytes padded + fromIntegral r360))

geometryValue :: RawGeometry -> Value
geometryValue g = object
  [ "destination" .= hex32 (rgDestination g), "left" .= rgLeft g, "top" .= rgTop g, "width" .= rgWidth g
  , "height" .= rgHeight g, "packing" .= (if rgPacked12 g then "packed12" else "u16" :: T.Text), "format" .= rgFormat g
  , "row_bytes" .= rgRowBytes g, "pitch" .= rgPitch g ]

-- | Sample pairs of one row segment: U16 is two little-endian halfwords, Packed12 is
-- {a, a>>8 | b<<4, b>>4} (FujiMod emulator-parts-sensor sensor.rs write_rows).
decodePairs :: Bool -> B.ByteString -> [Word32]
decodePairs packed bytes
  | packed = concat [ [b 0 .|. (b 1 .&. 0xf) `shiftL` 8, b 1 `shiftR` 4 .|. b 2 `shiftL` 4] | i <- [0, 3 .. B.length bytes - 3], let b k = fromIntegral (B.index bytes (i + k)) ]
  | otherwise = [ fromIntegral (le bytes i 2) | i <- [0, 2 .. B.length bytes - 2] ]

newtype GuestInstructions = GuestInstructions Integer
newtype DeviceRegisterBank = DeviceRegisterBank [Word32]

data ImageInputObservation = ImageInputObservation
  { inputInstructions :: GuestInstructions, inputRegisters :: DeviceRegisterBank
  , inputCaptureAck :: Bool, inputCaptureIrqSent :: Bool }

instance FromJSON ImageInputObservation where
  parseJSON = A.withObject "image-input-fingerprint reply" $ \reply -> do
    instructions <- GuestInstructions <$> reply A..: "instructions"
    fingerprint <- reply A..: "fingerprint"
    state <- fingerprint A..: "state"
    registers <- state A..: "r"
    unless (length registers == 256) (fail "image-input register bank does not contain 256 words")
    ImageInputObservation instructions (DeviceRegisterBank registers)
      <$> state A..: "capture_ack" <*> state A..: "capture_irq_sent"

imageInputState :: Bridge -> IO (ImageInputObservation, Fields)
imageInputState bridge = do
  reply <- call bridge (command "image-input-fingerprint" ["node" .= ("image_input" :: T.Text)])
  case fromJSON (Object reply) of
    A.Error reason -> harness ("image-input-fingerprint: " ++ reason)
    A.Success observation -> pure (observation, reply)

newtype RecorderContextIndex = RecorderContextIndex Word32
newtype RecorderContextBytes = RecorderContextBytes B.ByteString
data RecorderServiceState = NoRecorderContext | RecorderServiceState RecorderContextIndex RecorderContextBytes

recorderServiceState :: Bridge -> IO RecorderServiceState
recorderServiceState bridge = do
  selection <- readGuest bridge 0x015ad53c 4
  let index = fromIntegral (le selection 0 4) :: Word32
  if index > 200 then pure NoRecorderContext else do
    bytes <- readGuest bridge (0x015968f4 + index * 0x1d0) 0x1d0
    pure (RecorderServiceState (RecorderContextIndex index) (RecorderContextBytes bytes))

recorderServiceValue :: RecorderServiceState -> Value
recorderServiceValue NoRecorderContext = object ["context" .= Null, "unknown" .= ("no valid context selected" :: T.Text)]
recorderServiceValue (RecorderServiceState (RecorderContextIndex index) (RecorderContextBytes bytes)) = object
  [ "context" .= index, "bytes" .= hexBytes bytes
  , "goal_bits" .= bits 0, "completed_bits" .= bits 36, "deferred_bits" .= bits 64 ]
  where bits offset = [n | n <- [0 :: Int .. 216], B.index bytes (offset + n `div` 8) .&. (1 `shiftL` (n `mod` 8)) /= 0]

-- | Reads RAM independently of interrupt delivery, using the model's current destination and geometry.
rawSamples :: Bridge -> Maybe RampRasterWidth -> ImageInputObservation -> IO (Maybe (Maybe Bool, Value))
rawSamples bridge ramp observation = case rawGeometry configuration of
    Left reason -> pure (Just (Nothing, object ["geometry_unknown" .= reason
      , "device_configuration" .= tracedConfigurationValue configuration]))
    Right g
      | toInteger (physicalAddress (rgDestination g)) + toInteger (rgPitch g) * toInteger (rgHeight g) > 0x20000000 ->
          pure (Just (Nothing, object ["device_geometry" .= geometryValue g, "not_read" .= ("destination extent lies outside the first 512 MiB" :: T.Text)]))
      | otherwise -> do
          let unit = if rgPacked12 g then 3 else 4
              chunk = min (rgRowBytes g) (16 * unit) `div` unit * unit
              rows = nub [0, rgHeight g `div` 2, rgHeight g - 1]
              segments = nub [0, (rgRowBytes g - chunk) `div` unit * unit]
          readings <- forM rows $ \row -> forM segments $ \offset -> do
            let address = rgDestination g + fromIntegral (row * rgPitch g + offset)
            bytes <- readGuest bridge address chunk
            let firstColumn = offset `div` unit * 2
                actual = decodePairs (rgPacked12 g) bytes
                expected = fmap (\(RampRasterWidth w) -> [ fromIntegral (((rgTop g + row) * w + rgLeft g + firstColumn + k) `mod` 4096) | k <- [0 .. length actual - 1] ]) ramp
            pure (fmap (== actual) expected, object
              [ "row" .= row, "first_column" .= firstColumn, "address" .= hex32 address, "bytes" .= hexBytes bytes
              , "samples" .= actual, "expected" .= expected
              , "mismatches" .= fmap (\e -> length (filter id (zipWith (/=) e actual))) expected ])
          let flat = concat readings
          pure (Just (fmap and (mapM fst flat), object
            [ "device_snapshot_instructions" .= instructions, "device_geometry" .= geometryValue g
            , "device_configuration" .= tracedConfigurationValue configuration
            , "capture_ack" .= inputCaptureAck observation, "capture_irq_sent" .= inputCaptureIrqSent observation
            , "geometry_basis" .= ("image-input model fingerprint, not traced operands" :: T.Text)
            , "ramp_raster_width" .= fmap (\(RampRasterWidth w) -> w) ramp
            , "ramp_assumes" .= ("frame raster equals sensor raster, so readout sample (x, y) is frame pixel (x, y)" :: T.Text)
            , "segments" .= map snd flat ]))
  where
    GuestInstructions instructions = inputInstructions observation
    DeviceRegisterBank registers = inputRegisters observation
    configuration = Map.fromList [(fromIntegral (index * 4), (value, instructions)) | (index, value) <- zip [0 :: Int ..] registers]

newFiles :: FilePath -> CardView -> CardView -> IO [NewFile]
newFiles directory before after = fmap concat . forM (viewFolders after) $ \folder -> do
  let old = maybe [] folderEntries (find ((== folderName folder) . folderName) (viewFolders before))
      added = [e | e <- folderEntries folder, not (isDirectory e), entryName e `notElem` map entryName old]
  forM added $ \e -> do
    if entrySize e > 64 * 1024 * 1024
      then pure (NewFile False (object ["folder" .= C.unpack (folderName folder), "entry" .= entryValue e, "read" .= False]))
      else do
        (clusters, bytes) <- readFileBytes (viewCard after) e
        let name = C.unpack (folderName folder) ++ "_" ++ C.unpack (entryName e)
            soi = B.take 2 bytes == "\xff\xd8"
            eoi = B.length bytes >= 2 && B.drop (B.length bytes - 2) bytes == "\xff\xd9"
            fujifilm = "FUJIFILM" `B.isInfixOf` B.take 65536 bytes
        createDirectoryIfMissing True (directory </> "card-files")
        B.writeFile (directory </> "card-files" </> map (\c -> if c == ' ' then '_' else c) name) bytes
        pure (NewFile (soi && eoi && B.length bytes > 2)
          (object [ "folder" .= C.unpack (folderName folder), "entry" .= entryValue e
                  , "extents" .= map extentValue (extentsOf (viewVolume after) clusters)
                  , "sha256" .= digestText (digest bytes), "soi" .= soi, "eoi" .= eoi, "fujifilm_in_first_64k" .= fujifilm ]))

fileServiceLabel :: String -> T.Text
fileServiceLabel name = T.pack ("owned-file-service-" ++ name)

selectedFileCut :: Options -> Maybe FS.FileServiceCut
selectedFileCut options = case optColdFileService options of
  Just (ColdFileServicePath cut _) -> Just cut
  Nothing -> Nothing

startupFileEntries :: [String]
startupFileEntries = ["volume_attach_worker", "rebuild_catalog_worker", "find_first_entry_worker", "capacity_worker"]

requiredFileEntries :: FS.FileServiceCut -> FS.ColdFileService -> [String]
requiredFileEntries cut service
  | cut `elem` [FS.WholeFileService, FS.WholeFileServiceJournal] = filter (`elem` names) ["route", "read_worker"]
  | cut == FS.WholeFileServiceJournalTail = ["post", "read_worker"]
  | "route" `elem` names = filter (`elem` names) ["route", "read_worker"]
  | otherwise = [name | name <- names, name `notElem` startupFileEntries]
  where names = map FS.entryName (FS.coldEntries service)

fileServiceSites :: FS.FileServiceCut -> FS.ColdFileService -> [Site]
fileServiceSites cut service =
  [Site (FS.entryTarget entry) (fileServiceLabel name) "linked cold file service"
  | entry <- FS.coldEntries service, let name = FS.entryName entry,
    name `elem` ("open_worker" : "close_worker" : "seek_worker" : requiredFileEntries cut service)] ++
  [Site address label "bound owned call to retained filesystem"
  | FS.Boundary operation pc <- FS.coldBoundaries service,
    (address,label) <- [(pc,fileCallLabel operation), (pc+4,fileReturnLabel operation)]]

newtype CompletionTarget = CompletionTarget Word32

data CompletionBody = OpenInterceptor | StockCompletion Int Digest

data CompletionOperation = Transfer FS.FileOperation | SeekCompletion

completionName :: CompletionOperation -> T.Text
completionName (Transfer operation) = fileOperationName operation
completionName SeekCompletion = "seek"

data FileCompletionLayout = FileCompletionLayout
  { completionOperation :: CompletionOperation
  , completionLabel :: T.Text
  , completionCode :: Word32
  , completionFlagOffset :: Int
  , completionReturnsValue :: Bool
  , completionTarget :: CompletionTarget
  , completionBody :: CompletionBody
  }

fileCompletionLayouts :: [FileCompletionLayout]
fileCompletionLayouts =
  [ FileCompletionLayout (Transfer FS.Open) (fileServiceLabel "open_worker") 0x2c17 0x40 True (CompletionTarget 0x007217f0) OpenInterceptor
  , FileCompletionLayout (Transfer FS.Read) (fileServiceLabel "read_worker") 0x2c18 0x10 True (CompletionTarget 0x0121a8e4)
      (StockCompletion 56 (Digest "1f9ce6ac5ea38c4990b440506d5f8c50d2963ec0a6995f09d5e93dbe5b41bf49"))
  , FileCompletionLayout (Transfer FS.Close) (fileServiceLabel "close_worker") 0x2c1a 0x20 False (CompletionTarget 0x0121a988)
      (StockCompletion 52 (Digest "350341ba20d340b856b8fcd87dc1ab1a811957dec9f967eedd589963949a7402"))
  , FileCompletionLayout SeekCompletion (fileServiceLabel "seek_worker") 0x2c1c 0x14 False (CompletionTarget 0x0121a954)
      (StockCompletion 52 (Digest "e0f83126a503f4226aa5f7861f93088e7d23d9d6eef41e6d34ee1571d1661f66"))
  ]

checkFileCallbackGuest :: Bridge -> FS.ColdFileService -> IO ()
checkFileCallbackGuest bridge service = do
  checkStock forwardedOpenAddress 56 (Digest "ff2c696f36d28b4ef2964e8102f5727550b880315b81410230a218d89a8e2dc9")
  forM_ fileCompletionLayouts $ \layout -> do
    let CompletionTarget address = completionTarget layout
    case completionBody layout of
      OpenInterceptor -> unless (any ((== address) . FS.spanAddress) (FS.coldRetired service)) $
        checkStock address 68 (Digest "d8d74eb0efa932abe9886ee48dffdeb6e1a7d099a1e2d9ab5e51265f2c623735")
      StockCompletion bytes expected -> checkStock address bytes expected
  where
    checkStock address bytes expected = do
      body <- readGuest bridge address bytes
      require (digest body == expected) "PLAY file callback differs from its pinned stock bytes"

forwardedOpenAddress :: Word32
forwardedOpenAddress = 0x0121a8ac

forwardedOpenLabel :: T.Text
forwardedOpenLabel = "file-completion-forwarded-open"

mediaTask :: TR.TaskNumber
mediaTask = TR.TaskNumber 0x1c

readMediaTask :: Bridge -> IO TR.TaskDefinition
readMediaTask bridge = do
  task <- TR.readTaskDefinition (readGuest bridge) mediaTask >>= either harness pure
  let stack = TR.definitionStack task
  require (TR.definitionTaskId task == 0x1c && TR.definitionEntry task == 0x71fe7c
    && TR.stackSize stack == 0xc00 && TR.stackBase stack >= 0xa10200 && TR.stackBase stack <= 0xa5a200 - 0xc00)
    "PLAY media task differs from its X-M1 1.50 stack contract"
  pure task

callbackLabel :: FileCompletionLayout -> T.Text
callbackLabel layout = "file-completion-callback-" <> completionName (completionOperation layout)

fileCallbackSites :: [Site]
fileCallbackSites =
  Site forwardedOpenAddress forwardedOpenLabel "X-M1 1.50 PLAY open forwarded completion" :
  [ Site address (callbackLabel layout) "X-M1 1.50 PLAY completion"
  | layout <- fileCompletionLayouts, let CompletionTarget address = completionTarget layout ]

completionPayloadBytes :: FileCompletionLayout -> Int
completionPayloadBytes layout = completionFlagOffset layout + if completionReturnsValue layout then 12 else 8

fileCompletionReads :: [Site] -> Value
fileCompletionReads sites = object
  ([ K.fromString (hex32 (siteAddress site)) .=
      [currentTask, registerRead 0 12 False, registerRead 8 (completionPayloadBytes layout) True]
   | site <- sites, layout <- fileCompletionLayouts, siteLabel site == completionLabel layout ]
   ++ [K.fromString (hex32 address) .= (currentTask : saved layout)
      | layout <- fileCompletionLayouts, let CompletionTarget address = completionTarget layout]
   ++ [K.fromString (hex32 forwardedOpenAddress) .= [currentTask]])
  where
    currentTask = toJSON ([0x40054760,4] :: [Word32])
    saved layout = case completionBody layout of
      OpenInterceptor -> [toJSON ([0x91028c,4] :: [Word32])]
      StockCompletion {} -> []
    registerRead :: Int -> Int -> Bool -> Value
    registerRead offset bytes indirect = object
      (["register" .= (0 :: Int), "offset" .= offset, "bytes" .= bytes] ++ ["indirect" .= True | indirect])

fileCompletionSamples :: TR.TaskDefinition -> TraceLedger -> [Hit] -> Either String [Value]
fileCompletionSamples task ledger hits = do
  let layouts = Map.fromList [(completionLabel layout, layout) | layout <- fileCompletionLayouts]
      labels = forwardedOpenLabel : Map.keys layouts ++ map callbackLabel fileCompletionLayouts
      selected = filter ((`elem` labels) . hitLabel) hits
      counts = Map.fromListWith (+) [(hitLabel hit, 1 :: Integer) | hit <- selected]
      covered label = let n = Map.findWithDefault 0 label counts in n > 0 && n == sincePress ledger label
      paired _ [] = Right []
      paired node (worker : callback : rest) = do
        layout <- needed "worker before callback" (Map.lookup (hitLabel worker) layouts)
        unless (hitLabel callback == callbackLabel layout) (Left "PLAY file callback is out of order")
        (forwarded, remaining) <- case completionBody layout of
          StockCompletion {} -> Right (Nothing, rest)
          OpenInterceptor -> case rest of
            forward : others | hitLabel forward == forwardedOpenLabel -> Right (Just forward, others)
            _ -> Left "PLAY open interceptor did not invoke the expected stock callback"
        entry <- sample node layout worker callback forwarded
        (entry :) <$> paired node remaining
      paired _ _ = Left "PLAY file worker has no observed callback"
  unless (all covered labels) (Left "PLAY file completion observations are incomplete")
  node <- TR.taskNodeAddress mediaTask
  paired node selected
  where
    word :: B.ByteString -> Int -> Word32
    word bytes offset = fromIntegral (le bytes offset 4)
    needed label = maybe (Left ("PLAY file completion lacks " ++ label)) Right
    context node record = do
      core <- needed "core" (num "core" record :: Maybe Int)
      sp <- needed "stack pointer" (textAt "sp" record)
      address <- needed "decoded stack pointer" (parseHex32 sp)
      psr <- needed "processor status" (num "cpsr" record :: Maybe Word32)
      regions <- case KM.lookup "memory" record of
        Just (Array rows) -> traverse memoryWord (toList rows)
        _ -> Left "PLAY file completion lacks current task"
      case regions of
        current : extras | B.length current == 4 && word current 0 == node
          , core == 0 && psr .&. 31 == 0x13
          , let stack = TR.definitionStack task
          , TR.stackBase stack <= address && address <= TR.stackTop stack -> Right (core, sp, psr, extras)
        _ -> Left "PLAY file completion escaped the media task's SVC stack"
    memoryWord (String bytes) = decodeHex bytes
    memoryWord _ = Left "PLAY file completion memory is not hexadecimal"
    sample node layout hit callbackHit forwardedHit = do
      record <- asObject (hitRaw hit)
      callbackRecord <- asObject (hitRaw callbackHit)
      (core, sp, psr, _) <- context node record
      link <- needed "return site" (textAt "lr" record)
      instructions <- needed "instruction count" (hitInstructions hit)
      invoked <- needed "callback instruction count" (hitInstructions callbackHit)
      callbackLink <- needed "callback return site" (textAt "lr" callbackRecord)
      (_, callbackStack, callbackPsr, saved) <- context node callbackRecord
      status <- needed "callback status" (hitR0 callbackHit)
      forwarded <- traverse (\forward -> do
        case saved of
          [bytes] | B.length bytes == 4 && word bytes 0 == forwardedOpenAddress -> pure ()
          _ -> Left "PLAY open callback forwarding slot differs from the observed entry"
        at <- needed "forwarded callback instruction count" (hitInstructions forward)
        forwardRecord <- asObject (hitRaw forward)
        (_, forwardStack, forwardPsr, _) <- context node forwardRecord
        forwardLink <- needed "forwarded callback return site" (textAt "lr" forwardRecord)
        unless (invoked < at && hitR0 forward == Just status && hitR 1 forward == hitR 1 callbackHit)
          (Left "PLAY forwarded callback differs from the interceptor handback")
        pure (object ["target" .= forwardedOpenAddress, "instruction" .= at,
          "sp" .= forwardStack, "lr" .= forwardLink, "cpsr" .= forwardPsr])) forwardedHit
      let CompletionTarget target = completionTarget layout
      unless (invoked > instructions) (Left "PLAY file callback preceded its worker")
      headerAddress <- needed "header address" (hitR0 hit)
      ranges <- case KM.lookup "stack_memory" record of
        Just (Array rows) -> traverse (\row -> asObject row >>= needed "read bytes" . textAt "bytes" >>= decodeHex) (toList rows)
        _ -> Left "PLAY file completion lacks request reads"
      case ranges of
        [header, payload]
          | B.length header == 12, B.length payload == completionPayloadBytes layout
          , word header 0 .&. 0xffff == completionCode layout -> do
              let flags = completionFlagOffset layout
                  callback = word payload 0
                  blocking = word payload flags /= 0
              unless (callback == target) (Left "PLAY file callback differs from the posted request")
              value <- if completionReturnsValue layout
                then Just <$> needed "callback return value" (hitR 1 callbackHit)
                else Right Nothing
              let operation = completionOperation layout
                  position = case operation of
                    SeekCompletion -> Just (object ["handle" .= word payload 4, "low" .= word payload 8,
                      "high" .= word payload 12, "origin" .= word payload 16])
                    Transfer _ -> Nothing
              pure (object ["operation" .= completionName operation, "position" .= position,
                "instruction" .= instructions, "core" .= core, "sp" .= sp, "lr" .= link,
                "cpsr" .= psr, "header" .= headerAddress, "payload" .= word header 8,
                "callback" .= callback, "callback_instruction" .= invoked, "callback_lr" .= callbackLink,
                "callback_sp" .= callbackStack, "callback_cpsr" .= callbackPsr,
                "forwarded_callback" .= (forwardedOpenAddress <$ forwarded), "forwarded_delivery" .= forwarded,
                "status" .= status, "value" .= value, "blocking" .= blocking,
                "status_slot" .= word payload (flags+4),
                "result_slot" .= (if completionReturnsValue layout then Just (word payload (flags+8)) else Nothing)])
        _ -> Left "PLAY file completion request differs from its layout"

fileOperationName :: FS.FileOperation -> T.Text
fileOperationName FS.Open = "open"
fileOperationName FS.Read = "read"
fileOperationName FS.Close = "close"

fileCallLabel, fileReturnLabel :: FS.FileOperation -> T.Text
fileCallLabel operation = "owned-file-call-" <> fileOperationName operation
fileReturnLabel operation = "owned-file-return-" <> fileOperationName operation

fileBoundaryCalls :: TraceLedger -> [Hit] -> FS.ColdFileService -> Either String [Value]
fileBoundaryCalls ledger hits service = do
  let operations = map FS.boundaryOperation (FS.coldBoundaries service)
      labels = concatMap (\operation -> [fileCallLabel operation, fileReturnLabel operation]) operations
      selected = filter ((`elem` labels) . hitLabel) hits
      counts = Map.fromListWith (+) [(hitLabel hit, 1 :: Integer) | hit <- selected]
      ensure ok problem = if ok then Right () else Left problem
      value field = maybe (Left ("file boundary lacks " ++ field)) Right
      pair [] = pure []
      pair (callHit : returnHit : rest) = do
        operation <- value "entry label" (find ((== hitLabel callHit) . fileCallLabel) operations)
        entered <- value "call instruction count" (hitInstructions callHit)
        returned <- value "return instruction count" (hitInstructions returnHit)
        ensure (hitLabel returnHit == fileReturnLabel operation && returned > entered
          && case rest of [] -> True; next : _ -> maybe False (> returned) (hitInstructions next))
          "file boundary handback is unpaired or out of order"
        args <- mapM (\i -> value "argument register" (hitR i callHit)) (case operation of FS.Open -> [1,2]; FS.Read -> [0,1,2]; FS.Close -> [0])
        result <- value "return register" (hitR0 returnHit)
        others <- pair rest
        pure (object ["operation" .= fileOperationName operation, "arguments" .= args, "r0" .= result,
          "entered_instruction" .= entered, "returned_instruction" .= returned] : others)
      pair _ = Left "file boundary record ends with an unmatched call"
  ensure (all (\label -> Map.findWithDefault 0 label counts == sincePress ledger label) labels)
    "file boundary observation lost trace hits"
  pair selected

checkFileServiceGuest :: Bridge -> Journal -> Maybe StartupJournalPlan -> FS.ColdFileService -> IO ()
checkFileServiceGuest bridge journal plan service = do
  let spans = FS.coldBody service : FS.coldAreaCode service ++ FS.coldRetired service
      layout = FS.journalPlanAddress =<< FS.coldJournalProbe service
  forM_ spans $ \(FS.Span address expected) -> do
    actual <- readGuest bridge address (B.length expected)
    case [ at - address | Just at <- [layout], at >= address
         , toInteger at + 16 <= toInteger address + toInteger (B.length expected) ] of
      [] -> require (actual == expected) ("cold file service differs from its link at " ++ hex32 address)
      offset : _ -> do
        let (before, rest) = B.splitAt (fromIntegral offset) actual
            (bound, after) = B.splitAt 16 rest
            (expectedBefore, expectedRest) = B.splitAt (fromIntegral offset) expected
        require (before == expectedBefore && after == B.drop 16 expectedRest)
          ("cold file service differs from its link at " ++ hex32 address)
        require (B.take 4 bound == "\x53\x4a\x50\x31") "journal card layout magic differs"
        forM_ plan $ \p -> require
          (le bound 4 4 == fromIntegral (MI.extentFirst (journalSlotA p))
            && le bound 8 4 == fromIntegral (journalCardSectors p))
          ("journal card layout binds " ++ show (le bound 4 4) ++ "/" ++ show (le bound 8 4)
            ++ ", the gate plan binds " ++ show (MI.extentFirst (journalSlotA p)) ++ "/" ++ show (journalCardSectors p))
  note journal "cold-file-service-guest-bytes" (object
    ["spans" .= length spans, "bytes" .= sum (map (B.length . FS.spanBytes) spans)
    , "journal_layout_excluded" .= fmap (\at -> object ["address" .= at, "bytes" .= (16 :: Int)]) layout])

-- | Each key `browsePause` seconds after the last. The frame and the witness's trigger words are taken before the first key and
-- `pictureDelay` kernel ticks after the tick each press began in. A key with "-frames" keeps the frame of each of the next
-- `browseFrames` ticks: a key's reply can come between two drawings of one picture.
browse :: Recorder -> Bridge -> [T.Text] -> IO [Value]
browse _ _ [] = pure []
browse recorder bridge names = do
  first <- stepRecord bridge "photo-0"
  (first :) <$> forM (zip [1 :: Int ..] names) (\(index, name) -> do
    seconds <- replicateM (if index == 1 then browsePause else browsePause - pictureDelay `div` 100)
      (idleSecond recorder bridge >> wakeRecord bridge)
    let label = T.pack ("photo-" ++ show index)
    case T.stripSuffix "-frames" name of
     Just plain -> do
      before <- wakeRecord bridge
      pressed <- call bridge (command "key" ["key" .= plain, "settle_instructions" .= (1 :: Int)])
      first' <- stepRecord bridge (label <> "-tick-0")
      frames <- forM [1 .. browseFrames] (\tick -> do
        _ <- call bridge (command "idle-ticks" ["ticks" .= (120000 :: Int)])
        stepRecord bridge (label <> "-tick-" <> T.pack (show (tick :: Int))))
      pure (object ["key" .= plain, "reply" .= Object pressed, "seconds" .= seconds, "before" .= before, "frames" .= (first' : frames)])
     Nothing -> do
      begun <- kernelTick bridge
      pressed <- if name == "wait" then pure KM.empty else key bridge name
      idleUntil recorder bridge (begun + fromIntegral pictureDelay)
      record <- stepRecord bridge label
      pure (object ["key" .= name, "reply" .= Object pressed, "seconds" .= seconds, "after" .= record]))

-- | In seconds and in kernel ticks.
browsePause, pictureDelay, browseFrames :: Int
browsePause = 5
pictureDelay = 100
browseFrames = 60

kernelTick :: Bridge -> IO Word32
kernelTick bridge = (`littleWord` 0) <$> readMemory bridge 0x400c0800 4

-- | Idles to the kernel tick @end@, which may not have passed.
idleUntil :: Recorder -> Bridge -> Word32 -> IO ()
idleUntil recorder bridge end = do
  now <- kernelTick bridge
  require (now <= end) ("kernel tick " ++ show now ++ " is past " ++ show end)
  when (now < end) $ do
    case recorder of
      EachTick _ -> idleTick recorder bridge
      Unrecorded -> () <$ call bridge (command "idle-ticks" ["ticks" .= (120000 * fromIntegral (min 25 (end - now)) :: Int)])
    idleUntil recorder bridge end

-- | `EachTick` keeps a `wakeRecord` for each kernel tick, latest first.
data Recorder = Unrecorded | EachTick (IORef [Value])

-- | One kernel tick, 10 ms of board time.
idleTick :: Recorder -> Bridge -> IO ()
idleTick Unrecorded _ = pure ()
idleTick (EachTick records) bridge = do
  _ <- call bridge (command "idle-ticks" ["ticks" .= (120000 :: Int)])
  record <- wakeRecord bridge
  modifyIORef' records (record :)

-- | A second of board time, in quarters: one `idle-ticks` runs at most 90,000,000 instructions.
idleSecond :: Recorder -> Bridge -> IO ()
idleSecond recorder@(EachTick _) bridge = replicateM_ 100 (idleTick recorder bridge)
idleSecond Unrecorded bridge = replicateM_ 4 (call bridge (command "idle-ticks" ["ticks" .= (3000000 :: Int)]))

-- | Raises the cable and enumerates the device, with the wake record before and after.
plugIn :: Bridge -> IO Value
plugIn bridge = do
  before <- wakeRecord bridge
  raised <- call bridge (command "cable" ["connected" .= True])
  enumerated <- call bridge (command "enumerate" [])
  after <- wakeRecord bridge
  pure (object ["before" .= before, "cable" .= Object raised, "enumeration" .= Object enumerated, "after" .= after])

-- | Ends the route's traces, whose hits are bounded: the one site left is image 5's header, which never runs.
quietTrace :: Bridge -> IO ()
quietTrace bridge = () <$ call bridge (command "trace-sites" ["sites" .= object ["0x00bf1a00" .= ("unreached" :: T.Text)]])

-- | Idles a second at a time until core 0's witness block holds a fault code, for at most 300 s, then @after@ more.
toTerminal :: Recorder -> Int -> Bridge -> IO [Value]
toTerminal recorder after bridge = go (300 :: Int) where
  go 0 = harness "the test terminal did not come within 300 s"
  go left = do
    idleSecond recorder bridge
    block <- readMemory bridge 0xb20600 0xb0
    if B.all (== 0) (B.take 8 (B.drop 0x48 block)) then (:) <$> wakeRecord bridge <*> go (left - 1) else do
      record <- stepRecord bridge "terminal"
      replicateM_ after (idleSecond Unrecorded bridge)
      pure [record]

-- | The kernel tick; `helper_progress::USB_GATE`'s rows, for Tasks 2 and 7 the last releasing call and its time in ms;
-- the header of Task 7's last message (code, sender, receiver); core 0's TRIGGER, DUE_TICK and ACTIVITY_STAMP; the USB
-- reply words at 0x414698ac and 0x414698b8; and the USB driver's connect request flags, poll count and state.
wakeRecord :: Bridge -> IO Value
wakeRecord bridge = do
  let words' at count = (\bytes -> map (littleWord bytes) [0, 4 .. 4 * count - 4]) <$> readMemory bridge at (4 * fromIntegral count)
  tick <- kernelTick bridge
  rows <- words' 0xb200ec 4
  message <- words' 0x15c20c4 1
  trigger <- words' 0xb20638 3
  replies <- (++) <$> words' 0x414698ac 1 <*> words' 0x414698b8 1
  request <- concat <$> mapM (`words'` 1) [0x146a090, 0x146a0a4, 0x146a180]
  pure (object ["tick" .= tick, "task_2" .= take 2 rows, "task_7" .= drop 2 rows, "message" .= message
    , "trigger" .= trigger, "usb_reply" .= replies, "connect_request" .= request])

littleWord :: B.ByteString -> Int -> Word32
littleWord bytes at = foldr (\i rest -> rest * 256 + fromIntegral (B.index bytes (at + i))) 0 [0 .. 3]

-- | The frame, and `witness::page::core0`'s TRIGGER, DUE_TICK, ACTIVITY_STAMP, FAULT_A and FAULT_B.
stepRecord :: Bridge -> T.Text -> IO Value
stepRecord bridge label = do
  shot <- capture bridge label
  block <- readMemory bridge 0xb20600 0xb0
  wake <- wakeRecord bridge
  let word = littleWord block
  pure (object ["label" .= label, "capture" .= shotValue shot, "wake" .= wake, "trigger" .= word 0x38, "due_tick" .= word 0x3c
    , "activity_stamp" .= word 0x40, "fault_a" .= word 0x48, "fault_b" .= word 0x4c])

runRoute :: Options -> Maybe NativeGateSpec -> Maybe PO.Package -> Maybe FS.ColdFileService -> Maybe (TraceBoundary -> IO ()) -> IORef (Maybe PO.Witness) -> IORef (Maybe PO.QualificationEvidence) -> Word64 -> FilePath -> FilePath -> Bridge -> Journal -> Observed -> IO ()
runRoute options gate owned fileService telemetry ownedPreparation ownedWitness cardCapacity directory original bridge journal observed = do
  let route = optRoute options
      journalPlan = gate >>= gateStartupJournal
      fileCut = fromMaybe FS.WholeFileService (selectedFileCut options)
      resetPause = [Site start jpegResetPause "owned reset entry after pending status publication"
        | isJust telemetry, (PC.JpegReset, start, _) <- PO.deviceServices owned]
      receipt = fileService >>= FS.coldFileReceipt
      sites = routeSites route ++ (if route == PlayRoute then decodeObservationSites owned else [])
        ++ maybe [] (fileServiceSites fileCut) fileService ++ [site | isJust receipt, site <- fileCallbackSites]
      completionReads = ["reads" .= fileCompletionReads sites | isJust receipt]
  forM_ fileService (checkFileServiceGuest bridge journal journalPlan)
  forM_ journalPlan $ \plan -> do
    (_, sd) <- mediaState bridge
    require (sdSectors sd == fromIntegral (journalCardSectors plan))
      ("card model reports " ++ show (sdSectors sd) ++ " sectors, the gate plan binds " ++ show (journalCardSectors plan))
  mediaTaskAtReady <- forM receipt $ \placed -> do
    bytes <- readGuest bridge (FS.receiptBase placed) (fromIntegral (FS.receiptLength placed))
    require (B.all (== 0) bytes) "cold file receipt was already active before PLAY"
    forM_ fileService (checkFileCallbackGuest bridge)
    readMediaTask bridge
  _ <- call bridge (command "trace-sites" (["sites" .= object [K.fromString (hex32 (siteAddress s)) .= siteLabel s | s <- sites]] ++ completionReads))
  note journal "trace-sites" (toJSON (map siteValue sites))
  ownedPrefixAck <- forM owned $ \package -> do
    checkOwnedGuest bridge journal package
    armed <- call bridge (PO.watchRequest package)
    either harness pure (PO.validateWatchBegin package (Object armed))
    note journal "owned-playback-prefix-watch-begin" (Object armed)
    pure (Object armed)
  when (route == PlayRoute) $ do
    begun <- call bridge (command "jpeg-observation-begin" [])
    either harness pure (PJ.parseBegin (Object begun))
    writeIORef (obsJpegActive observed) True
    note journal "jpeg-observation-begin" (Object begun)
  (before, target, fixture) <- inspectCard cardCapacity journalPlan original directory BeforeRoute bridge journal $ \view -> do
    (target, fixture) <- verifyFixture view
    pure (view, target, fixture)
  note journal "card-before" (viewValue before)
  writeIORef (obsTarget observed) (Just target)
  note journal "fixture-through-media-read" fixture
  when (optShootWithoutLens options) $ shootWithoutLens bridge >>= note journal "shoot-without-lens-keys" . toJSON
  let setDial label = when (optSetDial options) $
        call bridge (command "mode-dial" ["position" .= windowDial]) >>= note journal label . Object
      wake label = when (optToTerminal options) $ wakeRecord bridge >>= note journal label
  wake "wake-ready"
  setDial "mode-dial"
  wake "wake-dial"
  hitsRead <- newIORef 0
  let foldBeforePress label = do
        (next, hits) <- readIORef hitsRead >>= traceHits bridge observed
        writeIORef hitsRead next
        foldHits observed BeforePress hits >>= note journal label
      -- A bridge reply holds at most 1 MiB, less than the hits of the start and these keys together.
      beforePlay name label = do
        foldBeforePress ("trace-before-" <> label)
        key bridge name >>= note journal ("before-play-" <> label) . Object
  when (optMenuFirst options) $ do
    forM_ ["menu", "down", "back"] $ \name -> beforePlay name name
    wake "wake-menu"
  when (optQuickMenu options) $ do
    forM_ [("q", "quick-menu"), ("back", "quick-back")] $ \(name, label) -> do
      beforePlay name label
      capture bridge label >>= note journal ("capture-" <> label) . shotValue
    wake "wake-quick-menu"
  prePressA <- capture bridge "pre-press-a"
  note journal "capture-pre-press-a" (shotValue prePressA)
  setDial "mode-dial-before-press"
  foldBeforePress "trace-before-press"
  startHits <- readIORef hitsRead
  writeIORef (obsHitIndex observed) (Just startHits)
  (sdFields0, sd0) <- mediaState bridge
  writeIORef (obsSdBefore observed) (Just sd0)
  note journal "media-state-before" (Object sdFields0)
  cells0 <- readCells bridge
  writeIORef (obsCellsBefore observed) (Just cells0)
  note journal "cells-before" (cellsValue cells0)
  shot0 <- capture bridge "pre-press"
  writeIORef (obsShotBefore observed) (Just shot0)
  writeIORef (obsPrePressStable observed) (Just (shotSha prePressA == shotSha shot0))
  note journal "capture-pre-press" (shotValue shot0)
  (input0, fingerprint0) <- imageInputState bridge
  note journal "image-input-before-press" (Object fingerprint0)
  recorderServiceState bridge >>= note journal "recorder-service-before-press" . recorderServiceValue
  rawSamples bridge (optRamp options) input0 >>= note journal "raw-samples-before-press" . maybe Null snd
  when (captureObservationEnabled (optCaptureObservation options)) $ do
    let armed = captureObservationSites route (optCaptureObservation options)
    -- The SDK also arms nine fixed instruction sites.
    require (length armed + 9 <= 256 && all ((<= 64) . B.length . TE.encodeUtf8 . siteLabel) armed)
      "capture observation sites exceed the SDK site or UTF-8 label bound"
    _ <- call bridge (command "trace-sites" ["sites" .= object [K.fromString (hex32 (siteAddress s)) .= siteLabel s | s <- armed]])
    note journal "capture-continuation-sites" (toJSON (map siteValue captureContinuationSites))
    note journal "capture-observation-selection" (captureObservationValue route (optCaptureObservation options))
    (_, remaining) <- traceHits bridge observed startHits
    foldHits observed BeforePress remaining >>= note journal "trace-before-observation"
    begun <- call bridge CS.beginRequest
    either harness pure (CS.validateBegin (Object begun))
    note journal "capture-observation-begin" (Object begun)
    writeIORef (obsHitIndex observed) Nothing
    writeIORef (obsHitFloor observed) (TraceHitFloor 0)
    state <- call bridge (command "capture-observation-state" [])
    note journal "capture-observation-pre-sequence" (Object state)
    at <- maybe (harness "capture state lacks instruction boundary") pure (objectAt "snapshot" state >>= num "instructions")
    writeIORef (obsCapture observed) (Just (CaptureProgress (CS.startCoverage at) Nothing CS.initialCursor False))
    _ <- captureObservationHits bridge journal observed
    pure ()
  forM_ owned $ \package -> when (PO.qualificationScope package `elem` [PO.JpegConsumers, PO.JpegLifecycle]) $
    observeConstructionState directory bridge journal
  prefixWitness <- forM (zip (maybe [] pure owned) (maybe [] pure ownedPrefixAck)) $ \(package, ack) -> do
    state <- call bridge (command "watch-state" [])
    ended <- call bridge (command "watch-end" [])
    note journal "owned-playback-prefix-watch-state" (Object state)
    note journal "owned-playback-prefix-watch-end" (Object ended)
    prefixWitness <- either harness pure (PO.witness package ack (Object state) (Object ended))
    note journal "owned-playback-prefix-witness" (PO.witnessValue prefixWitness)
    writeIORef ownedPreparation (Just prefixWitness)
    pure prefixWitness
  ownedAck <- forM owned $ \package -> do
    checkOwnedGuest bridge journal package
    armed <- call bridge (PO.watchRequest package)
    either harness pure (PO.validateWatchBegin package (Object armed))
    note journal "owned-playback-watch-begin" (Object armed)
    pure (Object armed)
  when (route == PlayRoute) $ do
    checkCompletionCaller bridge journal owned
    when (maybe True ((== PO.RetainedJpegDevice) . PO.deviceOwnership) owned) $
      forM_ PC.jpegDeviceServices $ \service -> do
        let (PC.PinnedBody low high (PC.SourceSha256 expected), _) = PC.jpegDeviceContract service
        bytes <- readGuest bridge low (fromIntegral (high-low))
        require (digestText (digest bytes) == expected) "retained JPEG service differs from pinned bytes"
    prefix <- jpegBatch directory bridge journal observed owned True
    note journal "jpeg-prefix-bus" (object
      ["empty" .= either (const False) (const True) (PJ.emptyBatch prefix), "qualified_play_jobs" .= False])
    _ <- call bridge (command "trace-sites"
      ([ "sites" .= object [K.fromString (hex32 (siteAddress s)) .= siteLabel s | s <- sites ++ resetPause]
      , "pauses" .= object ([K.fromText label .= (64 :: Int) | label <- ["jpeg-preview-copy","jpeg-start-store","jpeg-status-loaded","jpeg-endpoint-loaded","jpeg-request-released","jpeg-request-cancelled"]]
          ++ [K.fromText jpegResetPause .= (1 :: Int) | not (null resetPause)]) ] ++ completionReads))
    pure ()
  let advance = if route == PlayRoute then playbackAdvance directory bridge journal observed target owned telemetry else call bridge
  pressed <- if captureObservationEnabled (optCaptureObservation options)
    then captureAdvance bridge journal observed CS.ShutterSequence (routeInput route)
    else advance (routeInput route)
  writeIORef (obsPressReply observed) (Just pressed)
  note journal "press" (object ["input" .= routeInput route, "reply" .= Object pressed])
  when (captureObservationEnabled (optCaptureObservation options)) $
    note journal "capture-observation-phases" (fromMaybe Null (KM.lookup "phases" pressed))
  cells1 <- readCells bridge
  writeIORef (obsCellsAfterPress observed) (Just cells1)
  note journal "cells-after-press" (cellsValue cells1)
  (input1, fingerprint1) <- imageInputState bridge
  note journal "image-input-after-press" (Object fingerprint1)
  recorderServiceState bridge >>= note journal "recorder-service-after-press" . recorderServiceValue
  rawSamples bridge (optRamp options) input1 >>= note journal "raw-samples-after-press" . maybe Null snd
  journalRemaining <- forM journalPlan $ \plan -> do
    let path = directory </> "bridge" </> "native-application.json"
    present <- doesFileExist path
    prefix <- if present then do
        report <- either (harness . ("native application report: " ++)) pure . A.eitherDecodeStrict' =<< B.readFile path
        case report of
          Object fields -> case objectAt "startup_journal" fields >>= KM.lookup "observed" of
            Just (Array items) -> mapM (\value -> case (fromJSON value :: Result Word32) of
              Success lba -> pure lba
              Error _ -> harness "startup journal observed entry is not a sector address") (toList items)
            _ -> harness "native application report lacks its startup journal prefix"
          _ -> harness "native application report is not an object"
      else harness "native application report is missing before the route"
    require (length prefix <= length (journalWrites plan)) "startup journal prefix exceeds its plan"
    pure (drop (length prefix) (journalWrites plan))
  let window index quiet previous hitIndex = do
        commandsSoFar <- readIORef (obsCommands observed)
        let journalSettled = case journalRemaining of
              Nothing -> True
              Just expected -> [sdArgument c | (_, c) <- commandsSoFar, isWrite c] == expected
        if index > optWindows options || (quiet >= 2 && journalSettled)
          then pure previous
          else do
            (sdFields, sd) <- if index == 0 then mediaState bridge else do
              reply <- if captureObservationEnabled (optCaptureObservation options)
                then captureAdvance bridge journal observed CS.Window (command "capture-observation-window" [])
                else advance (command "capture-observation-window" [])
              note journal "capture-observation-window" (object ["window" .= index, "reply" .= Object reply])
              mediaState bridge
            values <- readCells bridge
            (count, traced, otherLabels, traceActive) <-
              if captureObservationEnabled (optCaptureObservation options) then do
                activity <- captureObservationHits bridge journal observed
                progress <- readIORef (obsCapture observed)
                pure (hitIndex, maybe Null captureProgressValue progress, Null, activity)
              else do
                (next, hits) <- traceHits bridge observed hitIndex
                record <- foldHits observed AfterPress (filter (\hit -> hitLabel hit `elem` map siteLabel sites) hits)
                let other = Map.fromListWith (+) [(hitLabel hit, 1 :: Int) | hit <- hits, hitLabel hit `notElem` map siteLabel sites]
                pure (next, record, toJSON other, any (routeActivity route) hits)
            let (seen, lost) = completedSince previous sd
                active = sdCompleted sd /= sdCompleted previous || sdAccepted sd /= sdAccepted previous || traceActive
            modifyIORef' (obsCommands observed) (++ [(index, c) | c <- seen])
            modifyIORef' (obsLost observed) (+ lost)
            unless (captureObservationEnabled (optCaptureObservation options)) $
              writeIORef (obsHitIndex observed) (Just count)
            writeIORef (obsCellsFinal observed) (Just values)
            (device, fingerprint) <- imageInputState bridge
            note journal "image-input-window" (object ["window" .= index, "reply" .= Object fingerprint])
            service <- recorderServiceState bridge
            note journal "recorder-service-window" (object ["window" .= index, "state" .= recorderServiceValue service])
            samples <- rawSamples bridge (optRamp options) device
            writeIORef (obsRaw observed) samples
            note journal "raw-samples-window" (object ["window" .= index, "samples" .= maybe Null snd samples])
            note journal "window" (object
              [ "window" .= index, "media_state" .= Object sdFields, "cells" .= cellsValue values
              , "trace" .= traced, "other_site_hit_counts" .= otherLabels
              , "sd_commands" .= map (sdCommandValue index) seen, "sd_commands_outside_history" .= lost ])
            window (index + 1) (if active || index == 0 then 0 else quiet + 1 :: Int) sd count
  final <- window (0 :: Int) (0 :: Int) sd0 startHits
  forM_ fileService (checkFileServiceGuest bridge journal journalPlan)
  forM_ ((,) <$> receipt <*> mediaTaskAtReady) $ \(placed, task) -> do
    settledTask <- readMediaTask bridge
    require (settledTask == task) "PLAY media task allocation changed"
    let stack = TR.definitionStack task
    writeJson (directory </> "file-worker-stack.json") (object
      ["task" .= TR.definitionTaskId task, "entry" .= TR.definitionEntry task, "creation" .= TR.definitionAddress task,
       "base" .= TR.stackBase stack, "bytes" .= TR.stackSize stack, "top" .= TR.stackTop stack])
    bytes <- readGuest bridge (FS.receiptBase placed) (fromIntegral (FS.receiptLength placed))
    B.writeFile (directory </> "file-receipt.bin") bytes
    ledger <- readIORef (obsLedger observed)
    hits <- readIORef (obsHits observed)
    completions <- either harness pure (fileCompletionSamples task ledger hits)
    writeJson (directory </> "file-completions.json") (toJSON completions)
    note journal "file-completions" (toJSON completions)
  when (route == PlayRoute) $ do
    tailBatch <- jpegBatch directory bridge journal observed owned False
    either harness pure (PJ.emptyBatch tailBatch)
    ended <- call bridge (command "trace-sites" ["sites" .= object [K.fromString (hex32 (siteAddress s)) .= siteLabel s | s <- sites]])
    note journal "playback-observation-ended" (Object ended)
  forM_ (zip (maybe [] pure owned) (maybe [] pure ownedAck)) $ \(package, ack) -> do
    checkOwnedGuest bridge journal package
    state <- call bridge (command "watch-state" [])
    note journal "owned-playback-watch-state" (Object state)
    ended <- call bridge (command "watch-end" [])
    note journal "owned-playback-watch-end" (Object ended)
    result <- either harness pure (PO.witness package ack (Object state) (Object ended))
    case prefixWitness of
      [prefix] -> writeIORef ownedWitness (Just (PO.qualificationEvidence prefix result))
      _ -> harness "owned preparation witness missing"
    note journal "owned-playback-witness" (PO.witnessValue result)
  writeIORef (obsSdFinal observed) (Just final)
  ledger <- readIORef (obsLedger observed)
  note journal "trace-ledger" (ledgerValue ledger)
  (device, fingerprint) <- imageInputState bridge
  note journal "image-input-final" (Object fingerprint)
  raw <- rawSamples bridge (optRamp options) device
  writeIORef (obsRaw observed) raw
  note journal "raw-samples" (maybe Null snd raw)
  when (route == PlayRoute) $ do
    pending <- readIORef (obsDecodePending observed)
    jobs <- readIORef (obsDecodeJobs observed)
    copyPending <- readIORef (obsDecodeCopy observed)
    releases <- readIORef (obsDecodeReleases observed)
    let programmed = sincePress ledger "jpeg-start-store"
        endpoints = sincePress ledger "jpeg-endpoint-loaded"
        released = sincePress ledger "jpeg-request-released" + sincePress ledger "jpeg-request-cancelled"
        covered = toInteger (length jobs) == programmed && programmed == endpoints && endpoints == released
          && released == toInteger (length releases)
    writeIORef (obsDecode observed) (Just (covered && isNothing pending && isNothing copyPending && not (null jobs) && all fst jobs && all releaseHolds releases,
      object ["completed_jobs" .= map snd jobs, "released_requests" .= map releaseValue releases, "unfinished_job" .= isJust pending
             , "programmed_jobs" .= programmed, "endpoint_loads" .= endpoints, "released_jobs" .= released, "all_jobs_sampled" .= covered]))
  decode <- readIORef (obsDecode observed)
  note journal "decode-binding" (maybe Null snd decode)
  (after, intact, added) <- inspectCard cardCapacity journalPlan original directory (if route == PlayRoute then AfterPlayback else AfterCapture) bridge journal $ \view -> do
    intact <- try (verifyFixture view)
    added <- newFiles directory before view
    pure (view, intact, added)
  note journal "card-after" (viewValue after)
  writeIORef (obsTargetAfter observed) (Just (either (\e -> const False (e :: IOException)) (const True) intact))
  writeIORef (obsNewFiles observed) added
  note journal "card-new-files" (toJSON (map newValue added))
  shot <- capture bridge "final"
  writeIORef (obsShotFinal observed) (Just shot)
  note journal "capture-final" (shotValue shot)
  forM_ journalPlan $ \plan -> do
    let readSlot extent = readSectors bridge (Sector (MI.extentFirst extent)) (MI.extentSectors extent)
    first <- readSlot (journalSlotA plan)
    second <- readSlot (journalSlotB plan)
    B.writeFile (directory </> "startup-slot-a.bin") first
    B.writeFile (directory </> "startup-slot-b.bin") second
    writeIORef (obsJournalSlots observed) (Just (digest first, digest second))
    note journal "startup-journal-slots" (object ["slot_a_sha256" .= digestText (digest first), "slot_b_sha256" .= digestText (digest second)])

-- Verdict -------------------------------------------------------------------------------------

-- | A gate must hold for a meaningful route; context is recorded without deciding it.
data Role = Gate | Context deriving (Eq)

data Finding = Finding { findingName :: T.Text, findingRole :: Role, findingHolds :: Bool, findingDetail :: Value, findingSource :: T.Text }

-- | A finding the run did not observe enough to decide carries the reason.
data Judged = Judged Finding (Maybe T.Text)

judgedValue :: Judged -> Value
judgedValue (Judged f unknown) = object
  [ "name" .= findingName f, "gate" .= (findingRole f == Gate)
  , "holds" .= (if isJust unknown then Nothing else Just (findingHolds f)), "unknown" .= unknown
  , "detail" .= findingDetail f, "source" .= findingSource f ]


newtype GateName = GateName T.Text

data StopBoundary
  = MachineStop
  | BridgeCommandFailure
  | HarnessFailure
  | BridgeExitFailure
  | OriginalCardChanged
  | RetiredStopOff
  | DiagnosticGateNotHeld GateName

stopBoundaryName :: StopBoundary -> T.Text
stopBoundaryName MachineStop = "machine-stop"
stopBoundaryName BridgeCommandFailure = "bridge-command-failure"
stopBoundaryName HarnessFailure = "harness-error"
stopBoundaryName BridgeExitFailure = "bridge-exit"
stopBoundaryName OriginalCardChanged = "card-original-changed"
stopBoundaryName RetiredStopOff = "retired-stop-off"
stopBoundaryName (DiagnosticGateNotHeld (GateName name)) = name

sessionStopBoundary :: Value -> Maybe StopBoundary
sessionStopBoundary (Object fields)
  | Just (String _) <- objectAt "boundary" fields >>= KM.lookup "failure" = Just MachineStop
  | Just (String _) <- KM.lookup "bridge_error" fields = Just BridgeCommandFailure
sessionStopBoundary _ = Nothing

-- | The bridge session's retired-span stop record (`emulation/fujimod-xm1/src/retired.rs`) says it was armed.
retiredArmed :: Value -> Bool
retiredArmed (Object fields) = (objectAt "retired" fields >>= KM.lookup "armed") == Just (Bool True)
retiredArmed _ = False

-- | Ordered findings; the first gate that does not hold, or is unknown, names where the route stopped.
verdict :: Maybe NativeGateSpec -> Maybe JournalEvidence -> Route -> Bool -> Observed -> IO ([Judged], Maybe GateName)
verdict gate evidence route lensOn observed = do
  pressReply <- readIORef (obsPressReply observed)
  stop <- readIORef (obsStop observed)
  commands <- readIORef (obsCommands observed)
  lost <- readIORef (obsLost observed)
  hits <- readIORef (obsHits observed)
  cellsAfterPress <- readIORef (obsCellsAfterPress observed)
  cellsFinal <- readIORef (obsCellsFinal observed)
  cellsBefore <- readIORef (obsCellsBefore observed)
  sdBefore <- readIORef (obsSdBefore observed)
  sdFinal <- readIORef (obsSdFinal observed)
  shotBefore <- readIORef (obsShotBefore observed)
  shotFinal <- readIORef (obsShotFinal observed)
  target <- readIORef (obsTarget observed)
  targetAfter <- readIORef (obsTargetAfter observed)
  added <- readIORef (obsNewFiles observed)
  prePressStable <- readIORef (obsPrePressStable observed)
  decode <- readIORef (obsDecode observed)
  ledger <- readIORef (obsLedger observed)
  raw <- readIORef (obsRaw observed)
  beforeHits <- readIORef (obsBeforeHits observed)
  recovered <- readIORef (obsRecovered observed)
  captureProgress <- readIORef (obsCapture observed)
  slots <- readIORef (obsJournalSlots observed)
  let settle = pressReply >>= objectAt "settle" >>= textAt "status"
      r0s label = [r | hit <- hitsAt label hits, Just r <- [hitR0 hit]]
      count = sincePress ledger
      registersOf label = [map (fmap hex32) (hitRegisters hit) | hit <- hitsAt label hits]
      cell values name = values >>= \v -> cellWord v name
      warning = cell cellsFinal "cached_warning"
      mediaStatus = cell cellsFinal "media_status"
      readCommands = [c | (_, c) <- commands, isRead c]
      writeCommands = [c | (_, c) <- commands, isWrite c]
      common =
        [ Finding "press-admitted" Gate (if route == ShutterSequenceRoute then isJust pressReply else isJust settle && settle /= Just "prior-render-pending")
            (if route == ShutterSequenceRoute then maybe Null Object pressReply else toJSON settle)
            "ram_push.rs shutter-sequence or render.rs settled key"
        , Finding "no-strict-model-stop" Gate (not (any ("the machine stopped" `isInfixOf`) stop)) (toJSON stop) "emulation/fujimod-xm1/src/machine.rs:224-229"
        , Finding "bridge-answered-every-command" Context (stop == Nothing) (toJSON stop) "emulation/fujimod-xm1/src/ram_push.rs:646-650"
        , Finding "no-card-warning" Gate (mediaStatus == Just 1 && maybe True (`notElem` [0x11, 0x12, 0x13]) warning)
            (object ["media_status" .= mediaStatus, "cached_warning" .= warning]) "reports/cardless-capture-feasibility.md:37-38"
        , Finding "pre-press-shooting-ui-mode" Gate (cell cellsBefore "ui_mode_current" == Just 3)
            (object ["ui_mode_current" .= cell cellsBefore "ui_mode_current", "shooting_mode" .= cell cellsBefore "shooting_mode"])
            "reports/service-shoot-feasibility.md:127; reports/autofocus-static-map.md:35"
        , Finding "pre-press-frames-identical" Context (prePressStable == Just True) (toJSON prePressStable) "screenshots pre-press-a.png and pre-press.png" ]
      journalFindings =
        [ Finding "startup-journal-writes-match-plan" Gate holds detail
            "native gate startup_journal; bridge native-application.json; media-state window census"
        | plan <- maybe [] pure (gate >>= gateStartupJournal), let (holds, detail) = journalVerdict plan ]
      journalVerdict plan =
        let planned = journalWrites plan
            bridgeWrites = maybe [] evidenceObserved evidence
            records = recordStarts writeCommands
            harnessWrites = fromMaybe [] records
            remaining = drop (length bridgeWrites) planned
            slotsMatch = case slots of
              Just (Digest first, Digest second) ->
                (first /= T.unpack (journalSlotASha plan)) == (MI.extentFirst (journalSlotA plan) `elem` planned)
                  && (second /= T.unpack (journalSlotBSha plan)) == (MI.extentFirst (journalSlotB plan) `elem` planned)
              Nothing -> False
            counterMatch = case (sdBefore, sdFinal) of
              (Just start, Just end) -> sdAccepted end >= sdAccepted start
                && sdAccepted end - sdAccepted start == 8 * fromIntegral (length harnessWrites)
              _ -> False
            holds = maybe False evidencePassed evidence && bridgeWrites == take (length bridgeWrites) planned
              && records == Just remaining
              && counterMatch && slotsMatch && lost == 0
            detail = object
              [ "planned" .= planned, "bridge_observed" .= bridgeWrites, "harness_observed" .= harnessWrites
              , "bridge_passed" .= fmap evidencePassed evidence, "bridge_complete" .= fmap evidenceComplete evidence
              , "bridge_reason" .= (evidence >>= evidenceReason)
              , "slot_a_sha256" .= fmap (\(Digest first, _) -> first) slots
              , "slot_b_sha256" .= fmap (\(_, Digest second) -> second) slots
              , "accepted_writes_before" .= fmap sdAccepted sdBefore
              , "accepted_writes_final" .= fmap sdAccepted sdFinal
              , "commands_outside_history" .= lost ]
        in (holds, detail)
      play =
        [ Finding "playback-ui-mode" Gate (cell cellsAfterPress "ui_mode_current" == Just 4 && cell cellsAfterPress "ui_mode_previous" == Just 3)
            (object [ "ui_mode_current_after_press" .= cell cellsAfterPress "ui_mode_current"
                    , "ui_mode_previous_after_press" .= cell cellsAfterPress "ui_mode_previous"
                    , "ui_mode_request_r0" .= r0s "ui-mode-request", "mode_3_to_4_setup_hits" .= count "ui-mode-3-to-4-setup"
                    , "play_redecision_hits" .= count "play-mode-redecision"
                    , "ui_mode_current_final" .= cell cellsFinal "ui_mode_current" ])
            "private-data/analysis/x-m1-1.50/af/functions/00d350c4.c (selector 2 sets pending 4); 00d3c3b4.c"
        , Finding "target-sectors-read" Gate (maybe False (\t -> any (touches (targetFile t)) readCommands) target)
            (object [ "reads" .= length readCommands
                    , "folder_reads" .= maybe 0 (\t -> length (filter (touches (targetFolder t)) readCommands)) target
                    , "target_reads" .= maybe 0 (\t -> length (filter (touches (targetFile t)) readCommands)) target
                    , "commands_outside_history" .= lost
                    , "file_open_hits" .= count "file-open", "file_read_hits" .= count "file-read"
                    , "exif_parser_hits" .= count "exif-parser" ])
            "emulation/fujimod-xm1/src/sd_host.rs:540-552,786-792"
        , Finding "final-frame-differs-from-pre-press-frame" Gate (isJust shotFinal && isJust shotBefore && fmap shotSha shotFinal /= fmap shotSha shotBefore)
            (object ["pre_press" .= fmap shotSha shotBefore, "final" .= fmap shotSha shotFinal])
            "emulation/fujimod-xm1/src/ram_push.rs:548-561"
        , Finding "decode-source-in-loaded-file" Context (maybe False fst decode) (maybe Null snd decode)
            "FujiMod crates/emulator-exr2-codecs/src/jpeg/decoder.rs:80-96; af/functions/00d99714.c, 0065a58c.c"
        , Finding "completed-decode-source-layout-and-extent" Gate (maybe False fst decode) (maybe Null snd decode)
            "emulation/Emulation/PlaybackDecode.hs; accepted ordered JPEG bus transactions attributed to immutable ordinary service spans"
        , Finding "fixture-unchanged-after" Gate (targetAfter == Just True) (toJSON targetAfter) "emulation/fujimod-xm1/src/sd_host.rs:364-374" ]
      results = r0s "admission-result"
      shutter =
        [ Finding "shoot-without-lens-on" Context lensOn
            (object [ "lens_word_0_before" .= cell cellsBefore "lens_word_0", "lens_word_1_before" .= cell cellsBefore "lens_word_1"
                    , "lens_word_0_final" .= cell cellsFinal "lens_word_0", "lens_word_1_final" .= cell cellsFinal "lens_word_1" ])
            "reports/autofocus-static-map.md:45-47"
        , Finding "s2-consumer-released" Context (cell cellsAfterPress "ui_consumer_state" == Just 3 && cell cellsBefore "ui_consumer_state" /= Just 3)
            (object ["before" .= cell cellsBefore "ui_consumer_state", "after_press" .= cell cellsAfterPress "ui_consumer_state"])
            "reports/full-system-emulation.md:492"
        , Finding "admitted" Gate (not (null results) && all (<= 1) results)
            (object [ "admission_results" .= results, "s2_warmup_hits" .= count "s2-state-4-warmup"
                    , "s2_capture_hits" .= count "s2-state-6-capture", "refusal_hits" .= count "admission-refusal" ])
            "reports/af-observation-plan.md:74-76; reports/autofocus-static-map.md:45"
        , Finding "save-chain-entered" Context (any ((> 0) . count) ["save-frame", "storage-machine-a", "storage-machine-b"])
            (object [ K.fromText (siteLabel s) .= count (siteLabel s) | s <- shutterSites ++ commonSites ])
            "reports/cardless-capture-feasibility.md:467-475"
        , Finding "card-written" Gate (maybe False (\b -> maybe False (\f -> sdAccepted f > sdAccepted b) sdFinal) sdBefore)
            (object [ "accepted_writes_before" .= fmap sdAccepted sdBefore, "accepted_writes_final" .= fmap sdAccepted sdFinal
                    , "dirty_before" .= fmap sdDirty sdBefore, "dirty_final" .= fmap sdDirty sdFinal
                    , "write_commands_seen" .= length writeCommands, "commands_outside_history" .= lost
                    , "write_protected_final" .= (sdFinal >>= sdProtected), "present_final" .= (sdFinal >>= sdPresent) ])
            "emulation/fujimod-xm1/src/sd_host.rs:742-746,802-808,1087-1096"
        , Finding "new-jpeg-on-card" Gate (any newJpeg added) (toJSON (map newValue added)) "DCIM walk through media-read"
        , Finding "fixture-unchanged-after" Gate (targetAfter == Just True) (toJSON targetAfter) "emulation/fujimod-xm1/src/sd_host.rs:364-374"
        , Finding "raw-open-requested" Context (any (== 0x00ed84cc) [r | hit <- hitsAt "image-input-channel-open" hits, Just r <- [hitR 1 hit]])
            (object [ "channel_open_registers" .= registersOf "image-input-channel-open"
                    , "raw_stream_start_registers" .= registersOf "raw-stream-start"
                    , "raw_stream_stop_hits" .= count "raw-stream-stop", "raw_stream_clear_hits" .= count "raw-stream-clear"
                    , "raw_stream_cells_final" .= fmap hexBytes (cellsFinal >>= Map.lookup "raw_stream")
                    , "raw_stream_mode_final" .= fmap (\b -> le b 4 4) (cellsFinal >>= Map.lookup "raw_stream")
                    , "raw_stream_client_final" .= fmap (\b -> le b 8 4) (cellsFinal >>= Map.lookup "raw_stream") ])
            "af/functions/00edb630.c, 00d9f0b0.c, 00663040.c"
        , Finding "raw-open-returned-success" Context (0 `elem` r0s "raw-open-result")
            (object ["caller_arguments" .= registersOf "raw-open-call", "return_values" .= r0s "raw-open-result"
                    , "registrar_arguments" .= registersOf "image-input-register-irq-call"
                    , "registrar_results" .= r0s "image-input-register-irq-result"
                    , "inhibition_values" .= map (hitR 3) (hitsAt "image-input-channel-2-inhibition" hits)
                    , "enable_calls" .= registersOf "image-input-channel-2-enable-call"])
            "id5 d9f348/d9f34c; id4 663174/663178/663198/6631bc"
        , Finding "raw-irq-handler-entered" Context (count "image-input-line-36" > 0)
            (object [ "line_36_hits" .= count "image-input-line-36", "line_37_hits" .= count "image-input-line-37"
                    , "line_38_hits" .= count "image-input-line-38", "raw_callback_hits" .= count "raw-stream-callback"
                    , "raw_client_posts" .= r0s "raw-client-post", "raw_client_post_hits" .= count "raw-client-post"
                    , "first_line_36_instructions" .= fmap line36Instructions (ledgerFirstLine36 ledger)
                    , "last_line_36_instructions" .= fmap line36Instructions (ledgerLastLine36 ledger)
                    , "image_input_stores_since_press" .= sum [count (siteLabel s) | s <- imageInputStoreSites] ])
            "af/functions/00664c28.c, 00ed84cc.c; FujiMod emulator-exr2-isp-input/src/input.rs:625-674,809-817"
        , Finding "raw-dma-matches-ramp12" Context (maybe False ((== Just True) . fst) raw) (maybe Null snd raw)
            "FujiMod emulator-exr2-isp-input/src/input.rs:675-727; emulator-parts-sensor/src/sensor.rs:665-733"
        , Finding "ui-816-posted-after-press" Context (0x816 `elem` r0s "ui-notification-post")
            (object [ "ui_816_posts_before_press_kept" .= [hitRaw hit | hit <- hitsAt "ui-notification-post" beforeHits, hitR0 hit == Just 0x816]
                    , "ui_816_posts_after_press" .= [hitRaw hit | hit <- hitsAt "ui-notification-post" hits, hitR0 hit == Just 0x816]
                    , "ui_notification_ids" .= map hex32 (r0s "ui-notification-post"), "ui_notification_hits" .= count "ui-notification-post"
                    , "machine_15_command_19_state_5_hits" .= count "reccont-15-command-19-state-5"
                    , "df2378_call_registers" .= registersOf "reccont-15-df2378-call"
                    , "df2378_results" .= map hex32 (r0s "reccont-15-df2378-result")
                    , "machine_4d_completion_inputs" .= [ (fmap hex32 (hitR 0 hit), fmap hex32 (hitR 1 hit)) | hit <- hitsAt "reccont-4d-completion-inputs" hits ]
                    , "reccont_4e_messages" .= map (fmap hex32 . hitR 3) (hitsAt "reccont-4e-message" hits)
                    , "reccont_15_commands" .= r0s "reccont-15-command", "reccont_submit_ops" .= r0s "reccont-submit"
                    , "reccont_4e_state_9_query" .= r0s "reccont-4e-state-9-query"
                    , "modal_4a_state_8_returns" .= r0s "modal-4a-97-state-8-return"
                    , "modal_4a_state_final" .= cell cellsFinal "modal_4a_state"
                    , "reccont_class_final" .= cell cellsFinal "reccont_class" ])
            "af/functions/00e1dc9c.c, 00ddb5cc.c, 00dd68b8.c, 00c6ce48.c, 00e36208.c" ]
      findings = common ++ (if route == PlayRoute then play ++ journalFindings else shutter)
      routeEnded = isJust targetAfter
      traceComplete = isNothing stop || isJust recovered
      reasons =
        [ ("raw-dma-matches-ramp12", "no ramp comparison was made") | maybe True (isNothing . fst) raw ]
        ++ [ ("startup-journal-writes-match-plan", "the bridge wrote no startup journal report")
           | isJust (gate >>= gateStartupJournal), isNothing evidence ]
        ++ [ (name, "the route ended before its final card walk and capture") | not routeEnded
           , name <- ["final-frame-differs-from-pre-press-frame", "decode-source-in-loaded-file", "completed-decode-source-layout-and-extent", "card-written", "new-jpeg-on-card", "fixture-unchanged-after", "startup-journal-writes-match-plan"] ]
        ++ [ (name, "trace hits after the last collected window were not recovered") | not traceComplete
           , name <- ["target-sectors-read", "admitted", "save-chain-entered", "raw-open-requested", "raw-open-returned-success", "raw-irq-handler-entered", "ui-816-posted-after-press"] ]
        ++ [ (name, "bounded capture observation has missing event detail or an uncollected interval")
           | Just progress <- [captureProgress]
           , captureIncomplete progress
           , name <- ["admitted", "save-chain-entered", "raw-open-requested", "raw-open-returned-success", "raw-irq-handler-entered", "ui-816-posted-after-press"] ]
      judged = [Judged f (lookup (findingName f) reasons) | f <- findings]
      undecided (Judged f unknown) = findingRole f == Gate && (isJust unknown || not (findingHolds f))
  pure (judged, (\(Judged f _) -> GateName (findingName f)) <$> find undecided judged)

-- Main ----------------------------------------------------------------------------------------

data CardStat = CardStat Integer Rational Integer deriving (Eq)

cardStat :: FilePath -> IO CardStat
cardStat path = do
  status <- getSymbolicLinkStatus path
  require (isRegularFile status) (path ++ " is not a regular file")
  pure (CardStat (fromIntegral (fileSize status)) (toRational (modificationTimeHiRes status)) (fromIntegral (fileID status)))

statValue :: CardStat -> Value
statValue (CardStat size modified inode) = object ["size" .= size, "mtime" .= (fromRational modified :: Double), "inode" .= inode]

freshOutput :: FilePath -> IO FilePath
freshOutput supplied = do
  private <- canonicalizePath "private-data"
  path <- makeAbsolute supplied
  parent <- canonicalizePath (takeDirectory path)
  exists <- doesPathExist path
  require (splitDirectories private `isPrefixOf` splitDirectories parent && not exists && takeFileName path `notElem` ["", ".", ".."])
    "--output must be a new directory beneath private-data/"
  createDirectory path
  pure (parent </> takeFileName path)

writeJson :: FilePath -> Value -> IO ()
writeJson path value = BL.writeFile path (encode value <> "\n")

checkOwnedGuest :: Bridge -> Journal -> PO.Package -> IO ()
checkOwnedGuest bridge journal package = do
  actual <- forM (PO.guestArtifacts package) $ \(address, expected) -> do
    bytes <- B.concat <$> mapM (\offset -> readMemory bridge (address + fromIntegral offset) (min 4096 (B.length expected - offset))) [0,4096 .. B.length expected - 1]
    pure (address, bytes)
  note journal "owned-playback-artifact-comparison" (object
    [ "artifacts" .= [object ["address" .= hex32 address, "expected_hex" .= hexBytes expected, "actual_hex" .= hexBytes bytes]
      | ((address,expected),(_,bytes)) <- zip (PO.guestArtifacts package) actual]
    , "installer_scalar_contract" .= ("menu/ram_push_abi.h ABI 7; menu/ram_push_installer.c completed installation reports, no pointer fields" :: T.Text) ])
  either harness pure (PO.checkGuestArtifacts package actual)
  bodies <- forM (PO.originalBodies package) $ \(address, count) -> readMemory bridge address count
  either harness pure (PO.checkOriginalBodies package bodies)

data ConstructionCell = ConstructorRecord | ConstructorRequest | ConstructorDriver

observeConstructionState :: FilePath -> Bridge -> Journal -> IO ()
observeConstructionState directory bridge journal = do
  createDirectoryIfMissing True (directory </> "construction")
  snapshots <- forM [ConstructorRecord, ConstructorRequest, ConstructorDriver] $ \selected -> do
    let cell = case selected of
          ConstructorRecord -> Cell "record" 0x015b0bf8 0x65 "0x00e8fee4 develop job4 producer"
          ConstructorRequest -> Cell "request" 0x014c56f8 0x54 "0x00d98904 static request constructor"
          ConstructorDriver -> Cell "driver" 0x014c56f0 0x210 "channel9 record/resource/request/IRQ/configuration state"
        path = "construction" </> T.unpack (cellName cell) ++ ".bin"
    bytes <- readGuest bridge (cellAddress cell) (cellWidth cell)
    B.writeFile (directory </> path) bytes
    pure (object ["cell" .= cellName cell, "address" .= hex32 (cellAddress cell)
      , "bytes" .= B.length bytes, "sha256" .= digestText (digest bytes)
      , "path" .= path, "source" .= cellSource cell])
  note journal "owned-playback-construction-state" (object
    ["interval" .= ("paused after natural preparation, before prefix guard end" :: T.Text)
    , "snapshots" .= snapshots])

bindFileService :: FS.FileServiceCut -> B.ByteString -> Either String FS.ColdFileService
bindFileService FS.WholeFileService bytes = do
  service <- FS.bindColdFileService bytes
  case FS.coldJournalProbe service of
    Nothing -> FS.selectFileServiceCut FS.WholeFileService service
    Just _ -> FS.selectFileServiceCut FS.WholeFileServiceJournal service
bindFileService cut bytes = FS.bindColdFileService bytes >>= FS.selectFileServiceCut cut

main :: IO ()
main = do
  options <- getArgs >>= parseOptions
  selection <- either harness pure (PO.selection (optRoute options == PlayRoute) (optInstalled options) (optOwnedPlayback options))
  installed <- mapM PO.loadPackage selection
  cold <- case optColdPlayback options of
    Nothing -> pure Nothing
    Just (ColdPlaybackPaths parent runtime elf) -> do
      parentBytes <- B.readFile parent
      runtimeBytes <- B.readFile runtime
      elfBytes <- B.readFile elf
      Just <$> either harness pure (PO.bindColdPlayback parentBytes runtimeBytes elfBytes)
  fileService <- forM (optColdFileService options) $ \(ColdFileServicePath cut elf) ->
    B.readFile elf >>= \bytes -> either harness pure (bindFileService cut bytes)
  let owned = case cold of
        Just playback -> Just (PO.coldPackage playback)
        Nothing -> snd <$> installed
      trace = cold >>= PO.coldTelemetry
      playReceipt = cold >>= PO.coldPlayReceipt
  require (not (isJust playReceipt) || isJust (fileService >>= FS.coldFileReceipt))
    "the compact PLAY receipt requires the linked file witness"
  ownedWitness <- newIORef Nothing
  ownedPreparation <- newIORef Nothing
  directory <- freshOutput (optOutput options)
  card <- makeAbsolute (optCard options)
  firmware <- makeAbsolute (optFirmware options)
  nand <- makeAbsolute (optNand options)
  rom <- makeAbsolute (optBootRom options)
  runDocument <- case optRunDocument options of
    Just (RunDocumentPath path) -> makeAbsolute path
    Nothing -> pure (optSdk options </> "share/fujimod-xm1/xm1-150.json")
  nativeGate <- traverse (\(NativeSdGatePath path) -> makeAbsolute path) (optNativeSdGate options)
  let bridgePath = optSdk options </> "bin/fujimod-xm1-ram-push"
  forM_ ([bridgePath, runDocument, firmware, nand, rom] ++ maybe [] pure nativeGate) $ \path ->
    doesFileExist path >>= \present -> require present (path ++ " is missing")
  nativeGateSpec <- forM nativeGate $ \path -> do
    bytes <- B.readFile path
    value <- either (harness . ("native SD gate: " ++)) pure (A.eitherDecodeStrict' bytes)
    require (case value of
      Object fields -> KM.lookup "application_observation_end" fields == Just (String "ready")
      _ -> False) "media routes require the native SD application observation to end at ready"
    spec <- either (harness . ("native SD gate: " ++)) pure (parseNativeGate value)
    pure (digest bytes, spec)
  let nativeGateSha = fst <$> nativeGateSpec
      gateSpec = snd <$> nativeGateSpec
  bridgeSha <- fileDigest bridgePath
  require (bridgeSha == optBridgeSha options) ("bridge SHA-256 " ++ digestText bridgeSha ++ " differs from --bridge-sha256")
  runSha <- fileDigest runDocument
  forM_ (optRunDocumentSha options) $ \expected ->
    require (runSha == expected) ("run document SHA-256 " ++ digestText runSha ++ " differs from --run-document-sha256")
  when (optCaptureObservation options == SecondFilterSaveObservation) $ do
    runValue <- A.eitherDecodeStrict' <$> B.readFile runDocument
    require (case runValue of
      Right (Object fields) -> case KM.lookup "second_filter_scenario" fields of
        Just (String version) -> version `elem` ["second-filter-save-software-v1", "second-filter-save-software-v2"]
        _ -> False
      _ -> False) "save observation requires a second-filter-save-software-v1 or second-filter-save-software-v2 run document"
  composed <- forM (optComposedCapture options) $ \(ComposedCapture elf publications) -> do
    elfBytes <- B.readFile elf
    publicationBytes <- B.readFile publications
    either (harness . ("composed image: " ++)) pure (CU.bindComposedImage elfBytes publicationBytes)
  originalBefore <- cardStat card
  let CardStat originalSize _ _ = originalBefore
      cardCapacity = maybe (fromIntegral originalSize `div` 512)
        (fromIntegral . journalCardSectors) (gateSpec >>= gateStartupJournal)
  require (originalSize == toInteger cardCapacity * 512) "card image size differs from the planned card capacity"
  originalShaBefore <- fileDigest card
  createDirectory (directory </> "card")
  let copy = directory </> "card" </> "card.img"
  callProcess "cp" ["--reflink=auto", "--", card, copy]
  copyStat <- cardStat copy
  require (copyStat /= originalBefore && (let CardStat s _ _ = copyStat in s) == originalSize)
    "card copy is not a distinct file of the card's size"
  checkpoints <- makeAbsolute (maybe "private-data/emulator-checkpoints/xm1-ram-push-fujimod" id (optCheckpoints options))
  createDirectoryIfMissing True checkpoints
  let arguments =
        [ "--run", runDocument, "--boot-rom", rom, "--installed-dat", firmware
        , "--output", directory </> "bridge", "--ram-push-checkpoints", checkpoints, "--sd-card-image", copy ]
        ++ (case nativeGate of
          Nothing -> ["--adjustment-nand", nand]
          Just path -> ["--committed-nand", nand, "--programmed-settings", "--fresh-boot", "--native-sd-gate", path])
        ++ maybe [] (presentationSitesArguments . CU.composedPresentationSites) composed
  environment <- getEnvironment
  errors <- openBinaryFile (directory </> "bridge.stderr") WriteMode
  requests <- openBinaryFile (directory </> "bridge.stdin.jsonl") WriteMode
  replies <- openBinaryFile (directory </> "bridge.stdout.jsonl") WriteMode
  journal <- CS.openJournal (directory </> "observations.jsonl")
  writeJson (directory </> "invocation.json") (object
    [ "route" .= routeName (optRoute options), "bridge" .= bridgePath, "bridge_sha256" .= digestText bridgeSha
    , "run_document" .= runDocument, "run_document_sha256" .= digestText runSha
    , "run_document_selected" .= isJust (optRunDocument options)
    , "native_sd_gate_sha256" .= fmap digestText nativeGateSha
    , "expect_ramp12_width" .= fmap (\(RampRasterWidth w) -> w) (optRamp options)
    , "composed" .= fmap CU.composedImageJson composed
    , "arguments" .= arguments, "card_original" .= card, "card_original_stat" .= statValue originalBefore
    , "card_original_sha256" .= digestText originalShaBefore
    , "card_copy_stat" .= statValue copyStat, "windows" .= optWindows options
    , "capture_continuation_observation" .= captureObservationEnabled (optCaptureObservation options)
    , "capture_observation" .= captureObservationValue (optRoute options) (optCaptureObservation options)
    , "shoot_without_lens" .= optShootWithoutLens options, "window_dial" .= windowDial ])
  (Just input, Just output, _, process) <- createProcess (proc bridgePath arguments)
    { std_in = CreatePipe, std_out = CreatePipe, std_err = UseHandle errors, cwd = Just directory
    , env = Just (environment ++ [("XM1_KEY_RELEASE_LOG", directory </> "key-release.jsonl"), ("XM1_KEY_RELEASE_ROUTE", "issue124-" ++ routeName (optRoute options))]) }
  reader <- CS.newBoundedReader output
  let bridge = Bridge input reader requests replies
      snapshotFor storage boundary = do
        let label = traceBoundaryName boundary
        pending <- readGuest bridge (PO.coldPendingWord storage) 4
        bytes <- readGuest bridge (PO.coldTraceStart storage) (PO.coldTraceBytes storage)
        B.writeFile (directory </> ("jpeg-trace-" ++ label ++ ".bin")) bytes
        B.writeFile (directory </> ("jpeg-pending-" ++ label ++ ".bin")) pending
        forM_ playReceipt $ \r -> do
          compact <- readGuest bridge (PO.coldPlayReceiptStart r) (PO.coldPlayReceiptBytes r)
          case boundary of
            TraceReady -> require (B.all (== 0) compact) "compact PLAY receipt was already active before PLAY"
            _ -> pure ()
          B.writeFile (directory </> ("jpeg-receipt-" ++ label ++ ".bin")) compact
        note journal "jpeg-telemetry" (object ["boundary" .= label, "bytes" .= B.length bytes, "pending_sha256" .= digestText (digest pending)])
      snapshotTrace = snapshotFor <$> trace
      snapshot boundary = forM_ snapshotTrace ($ boundary)
  observed <- newObserved
  outcome <- try $ do
    startOptions <- event bridge "start-options"
    note journal "start-options" (Object startOptions)
    start <- case installed of
      Nothing -> pure (object ["command" .= ("start" :: T.Text), "installed" .= Null])
      Just (selected, package) -> do
        record <- B.readFile (PO.installedDirectory selected </> "ram-push-install.json")
        either harness pure (PO.validateInstalled selected package record (Object startOptions))
    send bridge start
    ready <- event bridge "ready"
    forM_ installed $ \(selected, _) -> either harness pure (PO.validateReady selected start (Object ready))
    note journal "ready" (object ["checkpoint" .= KM.lookup "checkpoint" ready, "pre_attach" .= KM.lookup "pre_attach" ready])
    forM_ composed $ \image -> do
      mismatch <- CU.composedGuestMismatch (readGuest bridge) image
      forM_ mismatch (harness . ("booted composed image: " ++) . show)
      note journal "composed-image-verified" (CU.composedImageJson image)
    snapshot TraceReady
    noPhoto <- newIORef []
    let noPhotoStep label seconds = when (optNoPhoto options) $ do
          replicateM_ seconds (idleSecond Unrecorded bridge)
          step <- stepRecord bridge label
          modifyIORef' noPhoto (step :)
          readIORef noPhoto >>= writeJson (directory </> "no-photo.json") . toJSON . reverse
    stopped <- try (if optNoPhoto options
      then do
        _ <- call bridge (command "mode-dial" ["position" .= windowDial])
        key bridge "play" >>= note journal "no-photo-play" . Object
        noPhotoStep "no-photo" 20
      else runRoute options gateSpec owned fileService snapshotTrace ownedPreparation ownedWitness cardCapacity directory card bridge journal observed)
    case stopped of
      Left (BridgeStopped message) -> do
        writeIORef (obsStop observed) (Just message)
        note journal "bridge-stopped" (toJSON message)
        stoppedTrace <- try (snapshot TraceStopped)
        case stoppedTrace of
          Left e -> note journal "jpeg-telemetry-stop-error" (toJSON (displayException (e :: SomeException)))
          Right () -> pure ()
        jpegActive <- readIORef (obsJpegActive observed)
        when jpegActive $ do
          tailResult <- try (jpegBatch directory bridge journal observed owned False)
          case tailResult of
            Left e -> note journal "jpeg-observation-tail-error" (toJSON (displayException (e :: SomeException)))
            Right _ -> pure ()
        captureProgress <- readIORef (obsCapture observed)
        when (isJust captureProgress) $ do
          tailResult <- try $ do
            _ <- captureObservationHits bridge journal observed
            pure ()
          case tailResult of
            Left e -> note journal "capture-observation-tail-error" (toJSON (displayException (e :: SomeException)))
            Right () -> pure ()
          finished <- try (call bridge (command "finish" []))
          case finished of
            Left e -> note journal "capture-observation-finish-error" (toJSON (displayException (e :: SomeException)))
            Right reply -> note journal "finish" (Object reply)
      Right () -> do
        snapshot TraceDone
        records <- newIORef []
        let writeRecords = when (optTickRecords options) $
              readIORef records >>= writeJson (directory </> "tick-records.json") . toJSON . reverse
        flip finally writeRecords $ do
          let recorder = if optTickRecords options then EachTick records else Unrecorded
          when (optToTerminal options) $ quietTrace bridge
          browseSteps <- browse recorder bridge (optBrowse options)
          when (optPlug options && fmap gateCable gateSpec == Just CableOut) $ do
            plugged <- plugIn bridge
            writeJson (directory </> "plug-in.json") plugged
            note journal "plug-in" plugged
          unless (null (optServiceCommands options)) $ do
            answers <- runServiceCommands (idleTick recorder bridge) bridge (directory </> "service-usb") (optServiceWatch options) (optServiceCommands options)
            writeJson (directory </> "service-commands.json") (toJSON answers)
            note journal "service-commands" (toJSON answers)
          when (optRead options) $ forM_ (fileService >>= FS.coldFileReceipt) $ \file -> do
            (label, result) <- case playReceipt of
              Just play -> (,) "compact-play-usb" <$> readCompactPlay bridge (directory </> "compact-play-usb") file play
              Nothing -> (,) "play-files-usb" <$> readPlayFiles (idleTick recorder bridge) (optPlayPlan options)
                (if any (/= "wait") (optBrowse options) then AnotherPhoto else FirstPhotoOnly) bridge (directory </> "play-files-usb") file
            writeJson (directory </> label ++ ".json") result
            note journal (T.pack label) result
          noPhotoStep "after-read" 60
          forM_ (optSwitchWatch options) $ \watch -> do
            result <- runSwitchWatch bridge (directory </> "switch-watch-usb") watch
            writeJson (directory </> "switch-watch.json") result
            note journal "switch-watch" result
          terminal <- if optToTerminal options then toTerminal recorder (optAfterTerminal options) bridge else pure []
          unless (null (browseSteps ++ terminal)) $ writeJson (directory </> "browse.json") (toJSON (browseSteps ++ terminal))
          finished <- call bridge (command "finish" [])
          note journal "finish" (Object finished)
  jpegActive <- readIORef (obsJpegActive observed)
  when jpegActive $ do
    tailResult <- try (jpegBatch directory bridge journal observed owned False)
    case tailResult of
      Left e -> note journal "jpeg-observation-tail-error" (toJSON (displayException (e :: SomeException)))
      Right _ -> pure ()
  harnessError <- case outcome of
    Left e -> pure (Just (displayException (e :: SomeException)))
    Right () -> pure Nothing
  _ <- try (hClose input) :: IO (Either IOException ())
  exit <- waitForProcess process
  mapM_ hClose [errors, requests, replies]
  session <- do
    present <- doesFileExist (directory </> "bridge" </> "emulator-session.json")
    if present then either (const Null) id . A.eitherDecodeStrict' <$> B.readFile (directory </> "bridge" </> "emulator-session.json") else pure Null
  stopMessage <- readIORef (obsStop observed)
  hitIndex <- readIORef (obsHitIndex observed)
  case (stopMessage, hitIndex, session) of
    (Just _, Just from, Object o)
      | Just (Array contexts) <- KM.lookup "contexts" o, from <= length contexts
      , not (captureObservationEnabled (optCaptureObservation options))
      , rest <- drop from (toList contexts), parsed <- mapMaybe parseHit rest, length parsed == length rest -> do
          let sites = map siteLabel (routeSites (optRoute options)
                ++ maybe [] (fileServiceSites (fromMaybe FS.WholeFileService (selectedFileCut options))) fileService)
          traced <- foldHits observed AfterPress (filter ((`elem` sites) . hitLabel) parsed)
          writeIORef (obsRecovered observed) (Just (length rest))
          note journal "trace-recovered-from-session" (object ["from" .= from, "session_hits" .= length contexts, "trace" .= traced])
          readIORef (obsLedger observed) >>= note journal "trace-ledger" . ledgerValue
    (Just _, _, _) -> note journal "trace-recovered-from-session" Null
    _ -> pure ()
  originalAfter <- cardStat card
  originalShaAfter <- fileDigest card
  journalEvidence <- case gateSpec >>= gateStartupJournal of
    Nothing -> pure Nothing
    Just _ -> do
      let path = directory </> "bridge" </> "native-application.json"
      present <- doesFileExist path
      if present then do
          value <- A.eitherDecodeStrict' <$> B.readFile path
          pure (either (const Nothing) parseJournalEvidence value)
        else pure Nothing
  (routeFindings, routeStopped) <- verdict gateSpec journalEvidence (optRoute options) (optShootWithoutLens options) observed
  epochEvidence <- readIORef ownedWitness
  preparationWitness <- readIORef ownedPreparation
  ledger <- readIORef (obsLedger observed)
  afterPress <- readIORef (obsHits observed)
  let pairWitness = PO.playWitness <$> epochEvidence
      calls = fileBoundaryCalls ledger afterPress <$> fileService
      fileHits = Map.fromList [(siteLabel site,
        Map.findWithDefault 0 (siteLabel site) (ledgerCounts ledger) - Map.findWithDefault 0 (siteLabel site) (ledgerBeforePress ledger))
        | site <- maybe [] (fileServiceSites (fromMaybe FS.WholeFileService (selectedFileCut options))) fileService]
      fileCut = fromMaybe FS.WholeFileService (selectedFileCut options)
      startupEntries = maybe [] (filter (`elem` startupFileEntries) . map FS.entryName . FS.coldEntries) fileService
      entryLabels name = nub (fileServiceLabel name :
        [label | entry <- maybe [] FS.coldEntries fileService, FS.entryName entry == name,
          Just label <- [Map.lookup (FS.entrySite entry) (maybe Map.empty gateSites gateSpec)]])
      startupHits = Map.fromList [(fileServiceLabel name,
        Map.findWithDefault 0 (fileServiceLabel name) (ledgerBeforePress ledger))
        | name <- startupEntries]
      startupObserved = and [any (\label -> Map.findWithDefault 0 label (ledgerBeforePress ledger) > 0) (entryLabels name)
        | name <- startupEntries]
      fileEntriesObserved = maybe False (\service -> startupObserved
        && all (\name -> Map.findWithDefault 0 (fileServiceLabel name) fileHits > 0) (requiredFileEntries fileCut service)) fileService
  let ownedFindings = case owned of
        Nothing -> []
        Just package -> [Judged (Finding name Gate (maybe False predicate epochEvidence)
          (if PO.qualificationScope package `elem` [PO.JpegConsumers, PO.JpegLifecycle]
            then maybe Null PO.qualificationEvidenceValue epochEvidence
            else maybe Null PO.witnessValue pairWitness)
          "owned package bytes and loss-accounted SDK execution watch")
          (if maybe False predicate epochEvidence then Nothing else Just
            (if PO.qualificationScope package `elem` [PO.JpegConsumers, PO.JpegLifecycle]
              then "owned entry unobserved in its required preparation or PLAY interval"
              else "owned entry unobserved in the bounded PLAY interval"))
          | (name, predicate) <- PO.requiredEpochObservations package]
      fileFindings = [Judged (Finding "owned-file-service-read-path" Gate fileEntriesObserved
        (object ["play_hits" .= fileHits, "startup_hits" .= startupHits, "startup_entries" .= startupEntries])
        (if FS.ReadWorkersOnly == cut then "linked open, seek, read and close workers during PLAY"
          else "linked file-service router and read worker during PLAY")) Nothing
        | Just (ColdFileServicePath cut _) <- [optColdFileService options]]
      findings = routeFindings ++ ownedFindings ++ fileFindings
      fileStopped = if isJust fileService && not fileEntriesObserved then Just (GateName "owned-file-service-unobserved") else Nothing
      stopped = routeStopped <|> fileStopped <|> case owned of
        Nothing -> Nothing
        Just package -> if maybe False (PO.qualificationEpochsObserved package) epochEvidence then Nothing
          else Just (GateName (case PO.qualificationScope package of
            PO.PreparationPair -> "owned-playback-pair-unobserved"
            PO.JpegTransaction -> "owned-playback-jpeg-transaction-unobserved"
            PO.JpegConsumers -> "owned-playback-jpeg-consumers-unobserved"
            PO.JpegLifecycle -> "owned-playback-jpeg-lifecycle-unobserved"))
  recoveredCount <- readIORef (obsRecovered observed)
  captureProgress <- readIORef (obsCapture observed)
  jpegBatches <- readIORef (obsJpegBatch observed)
  forM_ captureProgress (note journal "capture-observation-interval" . captureProgressValue)
  let unchanged = originalAfter == originalBefore && originalShaAfter == originalShaBefore
      bridgeSucceeded = exit == ExitSuccess
      stoppedAt = sessionStopBoundary session
        <|> (BridgeCommandFailure <$ stopMessage)
        <|> (HarnessFailure <$ harnessError)
        <|> (if bridgeSucceeded then Nothing else Just BridgeExitFailure)
        <|> (if unchanged then Nothing else Just OriginalCardChanged)
        <|> (if retiredArmed session then Nothing else Just RetiredStopOff)
        <|> fmap DiagnosticGateNotHeld stopped
      reached = isNothing stoppedAt
      sessionField name = case session of
        Object o -> KM.lookup name o
        _ -> Nothing
  note journal "bridge-exit" (toJSON (show exit))
  CS.closeJournal journal
  writeJson (directory </> "result.json") (object $
    [ "schema" .= (1 :: Int)
    , "scope" .= ("emulated X-M1 1.50 " ++ (if isJust composed then "composed " else "stock ")
        ++ routeName (optRoute options) ++ " route on the granted FujiMod SDK; diagnostic reachability, not acceptance"
        ++ (case optRoute options of
              ShutterContactRoute -> "; one S2 contact (GPIO0.3, row6) with no host S1"
              ShutterSequenceRoute -> "; physical S1 hold, S1+S2, S1 hold, then both released; no firmware-state seeding"
              PlayRoute -> ""))
    , "route" .= routeName (optRoute options)
    , "run_document" .= runDocument, "run_document_sha256" .= digestText runSha
    , "trace_hit_counts" .= ledgerCounts ledger, "trace_hit_counts_before_press" .= ledgerBeforePress ledger
    , "trace_hits_kept_per_label_after_press" .= hitCap
    , "jpeg_bus_observation" .= object ["batches" .= jpegBatches, "raw_batch_directory" .= ("decode" :: T.Text)
        , "raw_batch_pattern" .= ("bus-N.json" :: T.Text), "range" .= ([4294324224,4294324524] :: [Word64])]
    , "capture_continuation_observation" .= fmap captureProgressValue captureProgress
    , "capture_observation" .= captureObservationValue (optRoute options) (optCaptureObservation options)
    , "diagnostic_reachability" .= reached
    , "acceptance" .= String "none: a changed frame with target reads can be READ ERROR or BUSY; rendered-JPEG playback and capture fidelity need inspection of the PNGs and receipts"
    , "stopped_at" .= fmap stopBoundaryName stoppedAt
    , "trace_hits_recovered_from_session" .= recoveredCount
    , "findings" .= map judgedValue findings
    , "harness_error" .= harnessError
    , "original_bridge_error" .= stopMessage
    , "bridge_exit" .= show exit
    , "bridge_exit_success" .= bridgeSucceeded
    , "bridge_boundary" .= sessionField "boundary"
    , "bridge_error" .= sessionField "bridge_error"
    , "retired" .= sessionField "retired"
    , "capture_evidence_error" .= sessionField "capture_evidence_error"
    , "checkpoint" .= sessionField "checkpoint"
    , "card_original_unchanged" .= unchanged
    , "card_original_sha256_before" .= digestText originalShaBefore
    , "card_original_sha256_after" .= digestText originalShaAfter
    , "media_inspection_reports" .= (["media-inspection-before.json", "media-inspection-after.json"] :: [T.Text]) ]
    ++ [ field .= observation | field <- ["second_filter_scenario", "second_filter_stock_zero"], Just observation <- [sessionField field] ]
    ++ [ "startup_journal" .= object
        (["planned" .= journalWrites plan, "slot_a_sha256" .= journalSlotASha plan, "slot_b_sha256" .= journalSlotBSha plan] ++
         case journalEvidence of
           Just evidence -> ["bridge_passed" .= evidencePassed evidence, "bridge_observed" .= evidenceObserved evidence,
             "bridge_complete" .= evidenceComplete evidence, "bridge_reason" .= evidenceReason evidence]
           Nothing -> []) | plan <- maybe [] pure (gateSpec >>= gateStartupJournal) ]
    ++ [ "owned_file_service" .= object
        (["entry_count" .= length (FS.coldEntries service), "play_hits" .= fileHits, "startup_hits" .= startupHits,
          "required_entries_observed" .= fileEntriesObserved] ++
         case calls of
           Just (Right receipts) -> ["retained_filesystem_calls" .= receipts]
           Just (Left problem) -> ["retained_filesystem_refusal" .= problem]
           Nothing -> []) | service <- maybe [] pure fileService ]
    ++ [ "owned_playback" .= object
        (concat [["installed" .= PO.installedDirectory selected, "package" .= PO.packageDirectory selected]
         | (selected, _) <- maybe [] pure installed] ++
        ["origin" .= (if isJust installed then "installed" else "native-sd" :: T.Text)
        , "witness" .= fmap PO.witnessValue pairWitness
        , "integrated_pair" .= maybe False (\w -> PO.sourceObserved w && PO.modeObserved w) pairWitness
        , "qualification_scope" .= PO.qualificationScopeText (PO.qualificationScope package)
        , "qualification_entries_observed" .= maybe False (PO.qualificationEpochsObserved package) epochEvidence
        , "epochs" .= object
            [ "preparation" .= fmap PO.witnessValue preparationWitness
            , "play" .= fmap PO.witnessValue pairWitness ]
        , "whole_playback_acceptance" .= False]) | package <- maybe [] pure owned ])
  forM_ findings $ \(Judged f unknown) -> putStrLn
    ((if isJust unknown then "unknown " else if findingHolds f then "holds " else "fails ")
      ++ (if findingRole f == Gate then "gate    " else "context ") ++ T.unpack (findingName f))
  unless unchanged (hPutStrLn stderr "media-route-smoke: the original card file's bytes, size, mtime or inode changed")
  unless bridgeSucceeded (hPutStrLn stderr ("media-route-smoke: bridge exited " ++ show exit))
  putStrLn ("result: " ++ directory </> "result.json")
  case (harnessError, reached) of
    (Just e, _) -> hPutStrLn stderr ("media-route-smoke: " ++ e) >> exitWith (ExitFailure 1)
    (Nothing, True) -> putStrLn "media-route-smoke: every diagnostic gate held; no playback or capture acceptance"
    (Nothing, False) -> do
      hPutStrLn stderr ("media-route-smoke: route stopped at " ++ maybe "unknown" (T.unpack . stopBoundaryName) stoppedAt)
      exitWith (ExitFailure 3)
