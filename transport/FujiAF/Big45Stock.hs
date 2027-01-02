{-# LANGUAGE OverloadedStrings #-}
module FujiAF.Big45Stock
  ( Mode(..), EpochSeconds(..), StockPaths(..), Pin(..), ExpectedDigest(..), ReaderExecutable(..), ReaderBinding(..)
  , productionPaths, runStock, module FujiAF.Big45Guard
  ) where

import Control.Concurrent (threadDelay)
import Control.Exception (onException, throwIO, tryJust)
import Control.Monad (filterM, forM_, unless)
import FujiAF.Big45Guard
import FujiAF.Big45Usb (bootNanoseconds, withRemovalWatch)
import qualified Crypto.Hash.SHA256 as SHA
import qualified Data.Aeson as Aeson
import Data.Aeson ((.:))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Bits ((.&.))
import Data.Char (isSpace)
import Data.IORef (newIORef, readIORef, writeIORef)
import Data.List (dropWhileEnd)
import qualified Data.Text as T
import Numeric (showHex)
import System.Directory (doesDirectoryExist, doesFileExist, listDirectory)
import System.FilePath ((</>), isAbsolute)
import System.IO (IOMode(..), hFlush, stdout, withBinaryFile)
import System.IO.Error (isDoesNotExistError)
import System.Posix.Files (deviceID, fileID, fileMode, getFileStatus, getSymbolicLinkStatus)
import System.Posix.Types (DeviceID, FileID, ProcessGroupID)
import Data.Time.Clock.POSIX (getPOSIXTime)
import Data.Word (Word64)
import Text.Read (readMaybe)

newtype EpochSeconds = EpochSeconds Integer
  deriving (Eq, Show)
newtype ExpectedDigest = ExpectedDigest String
  deriving (Eq, Show)
newtype ReaderExecutable = ReaderExecutable FilePath
  deriving (Eq, Show)
data Mode = Pre EpochSeconds | Post EpochSeconds FilePath (Maybe FilePath)
  deriving (Eq, Show)
data Pin = Pin FilePath ExpectedDigest
  deriving (Eq, Show)
data ReaderBinding = ReaderHeld | CheckReaderBinding (IO ())
data StockPaths = StockPaths
  { workspace :: FilePath
  , offlineChecker :: FilePath
  , usbTree :: FilePath
  , usbPort :: FilePath
  , portWaitNanoseconds :: Word64
  , monotonicNanos :: IO Word64
  , resultDirectory :: FilePath
  , inputPins :: [Pin]
  , withUsbWatch :: (IO () -> IO ()) -> IO ()
  , groupReapWindow :: Nanoseconds
  , ownerReportWindowStock :: Nanoseconds
  , groupAttestation :: ProcessGroupID -> IO Bool
  , readerBinding :: ReaderBinding
  , readerExecutable :: ReaderExecutable
  }

data PreInputs = PreInputs
  { receiptPath :: FilePath
  , receiptDigest :: ReceiptDigest
  , preArchive :: FilePath
  } deriving (Eq, Show)

data ReadyMode = ReadyPre EpochSeconds | ReadyPost EpochSeconds FilePath (Maybe FilePath) PreInputs
  deriving (Eq, Show)

newtype UsbBus = UsbBus Integer deriving (Eq, Show)
newtype UsbDevice = UsbDevice Integer deriving (Eq, Show)
data CameraAttachment = CameraAttachment FileID DeviceID UsbBus UsbDevice
  deriving (Eq, Show)

data AttachmentEvidence = AttachmentStable | CameraReadPending | AttachmentUncertain
  deriving (Eq)

boundReaderPath :: FilePath
boundReaderPath = "/nix/store/ws8m5i3ig4lvqdz9zhzk4xinq4bxvlpw-camera-bound"

attachmentArguments :: CameraAttachment -> [String]
attachmentArguments (CameraAttachment inode device (UsbBus bus) (UsbDevice address)) =
  [show (toInteger device), show (toInteger inode), show bus, show address]

productionPaths :: FilePath -> FilePath -> FilePath -> StockPaths
productionPaths root offline result =
  StockPaths root offline "/sys/bus/usb/devices" selectedPort (20 * 1000000000) bootNanoseconds result pins
    (withRemovalWatch selectedPort) (Nanoseconds 5000000000) (Nanoseconds 30000000000) (const (pure True))
    ReaderHeld
    (ReaderExecutable boundReaderPath)
  where
    selectedPort = "5-2"
    scratch = root </> "private-data/scratch"
    bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
    settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
    big1 = scratch </> "KD1Close/big1"
    big2 = scratch </> "KD1Close/big2"
    big3 = scratch </> "KD1Close/big3"
    boundReaderDigest = ExpectedDigest "22b33a3acac4a90bc47df23e50af6c496ed3f9e1c962d7574079da950af84cc3"
    pins =
      [ Pin offline (ExpectedDigest "346cddeaae7c7a53185a8548f4b841af236688a432fcb7a5329260eca63dc3ab")
      , Pin boundReaderPath boundReaderDigest
      , Pin (scratch </> "BodyBPump/inputs/task1-g1-plan.json") (ExpectedDigest "920ca56df8c7467554f7a4ea63eac2139412f622d3083095fa68f3d5b562da07")
      , Pin (scratch </> "BodyBPump/inputs/task1-stock-manifest.tsv") (ExpectedDigest "570a2b02fae0d2f1b7a4a4f8b64c6c63221c21ffb7c144b91063cff7a17f6716")
      , Pin (bundle </> "preread-plan.json") (ExpectedDigest "2b7ccceedb0acf3094de97d47fa5e217d6adfa24b1a61bfa1b5fc5d95b26af29")
      , Pin (bundle </> "log-map-plan.json") (ExpectedDigest "adecfc76f587dce0722419d4bb3f7d0c7b5890d448fd9b61079069e538d7b9dd")
      , Pin (bundle </> "conditions.json") (ExpectedDigest "7d222623fa56285a6d89ebaa1b88cd8274a8686827861b5e2bc038d26e6046c7")
      , Pin (bundle </> "session-conditions") (ExpectedDigest "2d33ed03a22bf27a7df2e4265261d9e658f234712e6233cc8722f325952c688b")
      , Pin (settings </> "settings-plan.json") (ExpectedDigest "f2cb505632d3125cb1943014a3f7fe8db6cab2836c42f9d2c040fd6b2368d55c")
      , Pin (settings </> "settings-windows") (ExpectedDigest "3e740557fa356b4c101988556ba81f816df2ae8560989c6cdca0de68093ce9f5")
      , Pin (big1 </> "r0-stock-plan.json") (ExpectedDigest "8f0f4648dd04eea09ebdb45161d56ec3f98fae49adc05ca34cbd2f6b622486ca")
      , Pin (big1 </> "r0-check.sh") (ExpectedDigest "4709633058416503f31caeaa869252ce23f2c6a23c5aa6373794b5835cb7f903")
      , Pin (big2 </> "tick-plan.json") (ExpectedDigest "de15431792b6e397f6c5669993cd8d873e7528727b4a379193c40620e41362f6")
      , Pin (big2 </> "tick-check.sh") (ExpectedDigest "03369598bdbd483cdb26dde3f4b187ae06cc1cb665b6475914647ee1510b840e")
      , Pin (big3 </> "settings-check.sh") (ExpectedDigest "26a313c84bbeb9f9fc1b04e0047513931196bfb227221bdfd4159fced3745803")
      , Pin (big3 </> "settings-menu-q.txt") (ExpectedDigest "e0e94a838fa2db5f4ee66722ce6e513e10a66e3b287e54c99435fc1059453b90")
      ]

sha256File :: FilePath -> IO String
sha256File path = withBinaryFile path ReadMode (go SHA.init)
  where
    go state handle = do
      chunk <- B.hGetSome handle (1024 * 1024)
      if B.null chunk
        then pure (concatMap byteHex (B.unpack (SHA.finalize state)))
        else go (SHA.update state chunk) handle
    byteHex b = let h = showHex b "" in if length h == 1 then '0':h else h

require :: Bool -> String -> IO ()
require condition message = unless condition (throwIO (userError message))

checkInputs :: StockPaths -> Mode -> IO ReadyMode
checkInputs paths mode = do
  forM_ (inputPins paths) $ \(Pin path expected) -> do
    actual <- sha256File path
    require (ExpectedDigest actual == expected) ("BIG45 stock input digest mismatch: " ++ path)
  let scratch = workspace paths </> "private-data/scratch"
      settingsPlan = scratch </> "APP1Stage/inputs/app1b-stock-reads/settings-plan.json"
      r0Plan = scratch </> "KD1Close/big1/r0-stock-plan.json"
  forM_ [settingsPlan, r0Plan] $ \path -> do
    modeBits <- (.&. 0o777) . fileMode <$> getFileStatus path
    require (modeBits == 0o600 || modeBits == 0o400) ("BIG45 stock plan mode is not private: " ++ path)
  case mode of
    Pre on -> pure (ReadyPre on)
    Post on before image -> do
      require (isAbsolute before) "BIG45 precheck directory must be absolute"
      forM_ ["stock-pre-receipt.json", "archive-path.txt"] $ \name -> do
        exists <- doesFileExist (before </> name)
        require exists ("BIG45 precheck file missing: " ++ name)
      forM_ ["log-map", "settings"] $ \name -> do
        exists <- doesDirectoryExist (before </> name)
        require exists ("BIG45 precheck directory missing: " ++ name)
      forM_ image $ \path -> do
        require (isAbsolute path) "BIG45 image read directory must be absolute"
        exists <- doesDirectoryExist path
        require exists "BIG45 image read directory does not exist"
      let receipt = before </> "stock-pre-receipt.json"
      digest <- ReceiptDigest . T.pack <$> sha256File receipt
      archive <- trim <$> readFile (before </> "archive-path.txt")
      require (isAbsolute archive) "BIG45 precheck archive path must be absolute"
      exists <- doesDirectoryExist archive
      require exists "BIG45 precheck archive directory does not exist"
      pure (ReadyPost on before image (PreInputs receipt digest archive))
  where
    trim = dropWhileEnd isSpace . dropWhile isSpace

unlessMissing :: IO a -> IO (Maybe a)
unlessMissing action = either (const Nothing) Just <$> tryJust missing action
  where missing failure = if isDoesNotExistError failure then Just () else Nothing

isCamera :: FilePath -> IO Bool
isCamera node = do
  vendor <- unlessMissing (B.readFile (node </> "idVendor"))
  case vendor of
    Just v | trim v == "04cb" -> (== "ff80") . trim <$> B.readFile (node </> "idProduct")
    _ -> pure False
  where trim = BC.dropWhileEnd isSpace . BC.dropWhile isSpace

serviceCameras :: StockPaths -> IO [FilePath]
serviceCameras paths = do
  nodes <- listDirectory (usbTree paths)
  filterM (isCamera . (usbTree paths </>)) nodes

captureAttachment :: StockPaths -> IO CameraAttachment
captureAttachment paths = do
  found <- serviceCameras paths
  require (found == [usbPort paths]) "BIG45 stock service camera is not alone at the selected port"
  let port = usbTree paths </> usbPort paths
      numeric name = do
        contents <- readFile (port </> name)
        case readMaybe contents of
          Just n | n > (0 :: Integer) -> pure n
          _ -> throwIO (userError ("BIG45 stock invalid USB " ++ name))
  status <- getFileStatus port
  bus <- UsbBus <$> numeric "busnum"
  device <- UsbDevice <$> numeric "devnum"
  pure (CameraAttachment (fileID status) (deviceID status) bus device)

waitForCamera :: Reader -> StockPaths -> IO CameraAttachment
waitForCamera reader paths = do
  preattached <- serviceCameras paths
  require (null preattached) "BIG45 stock camera was attached before arming"
  requireReading reader
  start <- monotonicNanos paths
  identity <- whileAdmitting reader (Nanoseconds (portWaitNanoseconds paths)) $ do
    putStrLn "READY BIG45 stock read" >> hFlush stdout
    let beforeDeadline = do
          now <- monotonicNanos paths
          require (now - start < portWaitNanoseconds paths) "BIG45 stock no service port within 20 seconds"
        loop = do
          requireReading reader
          attached <- isCamera (usbTree paths </> usbPort paths)
          beforeDeadline
          if attached then do
            attachment <- captureAttachment paths
            beforeDeadline
            pure attachment
          else threadDelay 50000 >> loop
    loop
  putStrLn "PORT_ATTACHED" >> hFlush stdout
  pure identity

requireAttachment :: StockPaths -> CameraAttachment -> IO ()
requireAttachment paths admitted = do
  current <- captureAttachment paths
  require (current == admitted) "BIG45 stock service camera attachment changed"

newtype ReceiptDigest = ReceiptDigest T.Text
  deriving (Eq, Show)
instance Aeson.FromJSON ReceiptDigest where
  parseJSON = Aeson.withText "SHA-256" $ \text ->
    if T.length text == 64 && T.all (\c -> c `elem` (['0'..'9'] ++ ['a'..'f'])) text
    then pure (ReceiptDigest text)
    else fail "invalid receipt digest"

data RestorationScope = RestorationByteMatch deriving (Eq, Show)
instance Aeson.FromJSON RestorationScope where
  parseJSON = Aeson.withText "restoration scope" $ \text ->
    if text == "body-b-stock-restoration-byte-match"
    then pure RestorationByteMatch
    else fail "unknown restoration scope"

data Restoration = Restoration
  { restorationScope :: RestorationScope
  , precheckDigest :: ReceiptDigest
  } deriving (Eq, Show)
instance Aeson.FromJSON Restoration where
  parseJSON = Aeson.withObject "restoration" $ \o -> Restoration
    <$> o .: "scope"
    <*> o .: "precheck_receipt_sha256"

runStock :: StockPaths -> Mode -> IO OperatorCommand -> (Notice -> IO ()) -> IO ()
runStock paths mode command notice = do
  verifyBinding <- case readerBinding paths of
    ReaderHeld -> throwIO (userError "BIG45 held: kernel usbdev_open can autoresume a replacement; terminal closure remains unqualified")
    CheckReaderBinding verify -> pure verify
  let ReaderExecutable executable = readerExecutable paths
  require (all isAbsolute [workspace paths, offlineChecker paths, resultDirectory paths, usbTree paths, executable]) "BIG45 stock paths must be absolute"
  present <- doesDirectoryExist (resultDirectory paths)
  require present "BIG45 stock result directory does not exist"
  let EpochSeconds on = case mode of Pre epoch -> epoch; Post epoch _ _ -> epoch
      ReaderExecutable camera = readerExecutable paths
      freezePlan = workspace paths </> "private-data/scratch/KD1Compose/inputs/kd1-acfd51da/preread-plan.json"
      output name = resultDirectory paths </> name
  start <- bootNanoseconds
  now <- getPOSIXTime
  admitted <- newIORef Nothing
  evidence <- newIORef AttachmentStable
  let remaining = max 0 (min 720 (fromInteger (on + 720) - now))
      deadline = Nanoseconds (start + floor (remaining * 1000000000))
      uncertain = writeIORef evidence AttachmentUncertain
      verify identity = requireAttachment paths identity `onException` uncertain
      readChecked reader identity plan destination logPath = do
        verify identity
        writeIORef evidence CameraReadPending
        (runGroup reader camera (["read-ram-admitted"] ++ attachmentArguments identity ++ [plan, destination]) logPath >> verify identity)
          `onException` uncertain
        writeIORef evidence AttachmentStable
      stillClear = do
        selected <- unlessMissing (getSymbolicLinkStatus (usbTree paths </> usbPort paths))
        presentCamera <- case selected of
          Just _ -> pure True
          Nothing -> not . null <$> serviceCameras paths
        status <- readIORef evidence
        pure $ if status /= AttachmentStable then UsbUncertain
          else if presentCamera then UsbPresent else UsbClear
      freeze reader = do
        identity <- readIORef admitted >>= maybe (throwIO (userError "BIG45 freeze has no admitted attachment")) pure
        readChecked reader identity freezePlan (output "freeze") (output "freeze.log")
      normal reader = do
        require (fromInteger on < now && remaining > 0) "BIG45 stock ON time is outside the 12-minute sitting"
        verifyBinding
        requireReading reader
        ready <- checkInputs paths mode
        requireReading reader
        identity <- waitForCamera reader paths
        writeIORef admitted (Just identity)
        runReads reader paths ready (verify identity) (readChecked reader identity)
  runSitting Sitting
    { quarantine = workspace paths </> "private-data/.big45-stock-5-2-quarantine"
    , terminalReport = output "stock-terminal.json"
    , legacyQuarantine = Just (workspace paths </> "private-data/scratch/.big45-stock-5-2-quarantine")
    , beforePermit = readIORef admitted >>= mapM_ verify
    , limits = Limits deadline (groupReapWindow paths) (ownerReportWindowStock paths)
    , clock = Nanoseconds <$> bootNanoseconds
    , operatorCommand = command
    , report = notice
    , withDetachWatch = withUsbWatch paths
    , usbClear = stillClear
    , attestGroupGone = groupAttestation paths
    } normal freeze

runReads :: Reader -> StockPaths -> ReadyMode -> IO () -> (FilePath -> FilePath -> FilePath -> IO ()) -> IO ()
runReads reader paths ready verify readChecked = do
  let scratch = workspace paths </> "private-data/scratch"
      bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
      settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
      big1 = scratch </> "KD1Close/big1"
      big2 = scratch </> "KD1Close/big2"
      big3 = scratch </> "KD1Close/big3"
      g1 = scratch </> "BodyBPump/inputs/task1-g1-plan.json"
      manifest = scratch </> "BodyBPump/inputs/task1-stock-manifest.tsv"
      result = resultDirectory paths
      output name = result </> name
      runLogged = runGroup reader
      script name path args = runLogged "bash" (path:args) (output name)
      EpochSeconds on = case ready of ReadyPre epoch -> epoch; ReadyPost epoch _ _ _ -> epoch
      readRam name plan = readChecked plan (output name) (output (name ++ ".log"))
  readRam "g1" g1
  writeFile (output "archive-path.txt") (output "g1" ++ "\n")
  readRam "preread" (bundle </> "preread-plan.json")
  readRam "log-map" (bundle </> "log-map-plan.json")
  case ready of
    ReadyPre _ -> do
      runLogged (offlineChecker paths) ["check-body-b-stock-pre", g1, manifest, output "g1"] (output "stock-pre-receipt.json")
      runLogged (bundle </> "session-conditions") ["check", bundle </> "conditions.json", output "preread"] (output "conditions.txt")
      runLogged (bundle </> "session-conditions") ["log-map", "show", output "log-map"] (output "log-map.txt")
    ReadyPost _ before _ inputs -> do
      let ReceiptDigest digest = receiptDigest inputs
      runLogged (offlineChecker paths) ["check-body-b-stock-restoration", g1, manifest, receiptPath inputs, T.unpack digest, preArchive inputs, output "g1"] (output "restoration.json")
      restorationBytes <- B.readFile (output "restoration.json")
      restoration <- either (throwIO . userError) pure (Aeson.eitherDecodeStrict' restorationBytes)
      require (restorationScope restoration == RestorationByteMatch && precheckDigest restoration == receiptDigest inputs) "BIG45 stock restoration receipt mismatch"
      runLogged (bundle </> "session-conditions") ["check", bundle </> "conditions.json", output "preread"] (output "conditions.txt")
      runLogged (bundle </> "session-conditions") ["log-map", "compare", before </> "log-map", output "log-map"] (output "log-map.txt")
  readRam "settings" (settings </> "settings-plan.json")
  case ready of
    ReadyPre _ -> pure ()
    ReadyPost _ before image _ -> case image of
      Just imageRead -> script "settings.txt" (big3 </> "settings-check.sh") [big3 </> "settings-menu-q.txt", imageRead, before </> "settings", output "settings"]
      Nothing -> script "settings.txt" (big3 </> "settings-check.sh") ["/dev/null", output "settings", before </> "settings", before </> "settings"]
  readRam "r0" (big1 </> "r0-stock-plan.json")
  script "r0.txt" (big1 </> "r0-check.sh") [output "r0", "nand"]
  readRam "tick" (big2 </> "tick-plan.json")
  end <- floor <$> getPOSIXTime
  script "tick.txt" (big2 </> "tick-check.sh") [output "tick", show on, show (end :: Integer)]
  verify
  readFile (output "tick.txt") >>= putStr
