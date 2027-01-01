{-# LANGUAGE OverloadedStrings #-}
module FujiAF.Big45Stock
  ( Mode(..), EpochSeconds(..), StockPaths(..), Pin(..), ExpectedDigest(..)
  , productionPaths, runStock
  ) where

import Control.Concurrent (threadDelay)
import Control.Exception (throwIO)
import Control.Monad (filterM, forM_, unless)
import qualified Crypto.Hash.SHA256 as SHA
import qualified Data.Aeson as Aeson
import Data.Aeson ((.:))
import qualified Data.ByteString as B
import Data.Bits ((.&.))
import Data.Char (isSpace)
import Data.List (dropWhileEnd)
import qualified Data.Text as T
import GHC.Clock (getMonotonicTimeNSec)
import Numeric (showHex)
import System.Directory (doesDirectoryExist, doesFileExist, doesPathExist, listDirectory)
import System.Exit (ExitCode(..))
import System.FilePath ((</>), isAbsolute)
import System.IO (IOMode(..), hFlush, stdout, withBinaryFile, withFile)
import System.Posix.Files (fileMode, getFileStatus)
import System.Process (CreateProcess(..), StdStream(..), createProcess, proc, waitForProcess)
import Data.Time.Clock.POSIX (getPOSIXTime)
import Data.Word (Word64)

newtype EpochSeconds = EpochSeconds Integer
  deriving (Eq, Show)
newtype ExpectedDigest = ExpectedDigest String
  deriving (Eq, Show)
data Mode = Pre EpochSeconds | Post EpochSeconds FilePath (Maybe FilePath)
  deriving (Eq, Show)
data Pin = Pin FilePath ExpectedDigest
  deriving (Eq, Show)
data StockPaths = StockPaths
  { workspace :: FilePath
  , offlineChecker :: FilePath
  , usbTree :: FilePath
  , usbPort :: FilePath
  , portWaitNanoseconds :: Word64
  , resultDirectory :: FilePath
  , inputPins :: [Pin]
  } deriving (Eq, Show)

productionPaths :: FilePath -> FilePath -> FilePath -> StockPaths
productionPaths root offline result = StockPaths root offline "/sys/bus/usb/devices" "5-2" (20 * 1000000000) result pins
  where
    scratch = root </> "private-data/scratch"
    bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
    settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
    big1 = scratch </> "KD1Close/big1"
    big2 = scratch </> "KD1Close/big2"
    big3 = scratch </> "KD1Close/big3"
    pins =
      [ Pin offline (ExpectedDigest "346cddeaae7c7a53185a8548f4b841af236688a432fcb7a5329260eca63dc3ab")
      , Pin (big3 </> "read-tool/camera-61caa149") (ExpectedDigest "61caa14964ff010c094a5e3ff0fdddd3f1b41818501797bf5886a2de7c3fa1b5")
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

checkInputs :: StockPaths -> Mode -> IO ()
checkInputs paths mode = do
  require (all isAbsolute [workspace paths, offlineChecker paths, resultDirectory paths, usbTree paths]) "BIG45 stock paths must be absolute"
  present <- doesDirectoryExist (resultDirectory paths)
  require present "BIG45 stock result directory does not exist"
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
    Pre _ -> pure ()
    Post _ before image -> do
      require (isAbsolute before) "BIG45 precheck directory must be absolute"
      forM_ ["stock-pre-receipt.json", "log-map", "archive-path.txt", "settings"] $ \name -> do
        exists <- doesPathExist (before </> name)
        require exists ("BIG45 precheck input missing: " ++ name)
      forM_ image $ \path -> do
        require (isAbsolute path) "BIG45 image read directory must be absolute"
        exists <- doesDirectoryExist path
        require exists "BIG45 image read directory does not exist"

isCamera :: FilePath -> IO Bool
isCamera node = do
  vendor <- doesFileExist (node </> "idVendor")
  productPresent <- doesFileExist (node </> "idProduct")
  if not (vendor && productPresent) then pure False else do
    v <- trim <$> readFile (node </> "idVendor")
    p <- trim <$> readFile (node </> "idProduct")
    pure (v == "04cb" && p == "ff80")
  where trim = dropWhileEnd isSpace . dropWhile isSpace

waitForCamera :: StockPaths -> IO ()
waitForCamera paths = do
  let port = usbTree paths </> usbPort paths
  already <- isCamera port
  require (not already) "BIG45 stock camera was attached before arming"
  putStrLn "READY BIG45 stock read" >> hFlush stdout
  start <- getMonotonicTimeNSec
  let loop = do
        attached <- isCamera port
        if attached then do
          nodes <- listDirectory (usbTree paths)
          cameras <- length <$> filterM (isCamera . (usbTree paths </>)) nodes
          require (cameras == 1) "BIG45 stock found multiple service cameras"
          putStrLn "PORT_ATTACHED"
        else do
          now <- getMonotonicTimeNSec
          require (now - start < portWaitNanoseconds paths) "BIG45 stock no service port within 20 seconds"
          threadDelay 50000
          loop
  loop

runLogged :: FilePath -> [String] -> FilePath -> IO ()
runLogged executable args logPath = do
  exists <- doesPathExist logPath
  require (not exists) ("BIG45 stock output already exists: " ++ logPath)
  withFile logPath WriteMode $ \handle -> do
    (_, _, _, child) <- createProcess (proc executable args) { std_out = UseHandle handle, std_err = Inherit }
    status <- waitForProcess child
    case status of
      ExitSuccess -> pure ()
      ExitFailure code -> throwIO (userError ("BIG45 stock step failed (" ++ show code ++ "): " ++ executable))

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

runStock :: StockPaths -> Mode -> IO ()
runStock paths mode = do
  checkInputs paths mode
  let scratch = workspace paths </> "private-data/scratch"
      bundle = scratch </> "KD1Compose/inputs/kd1-acfd51da"
      settings = scratch </> "APP1Stage/inputs/app1b-stock-reads"
      big1 = scratch </> "KD1Close/big1"
      big2 = scratch </> "KD1Close/big2"
      big3 = scratch </> "KD1Close/big3"
      g1 = scratch </> "BodyBPump/inputs/task1-g1-plan.json"
      manifest = scratch </> "BodyBPump/inputs/task1-stock-manifest.tsv"
      camera = big3 </> "read-tool/camera-61caa149"
      result = resultDirectory paths
      output name = result </> name
      readRam name plan = runLogged camera ["read-ram", plan, output name] (output (name ++ ".log"))
      script name path args = runLogged "bash" (path:args) (output name)
  let EpochSeconds on = case mode of Pre epoch -> epoch; Post epoch _ _ -> epoch
  now <- floor <$> getPOSIXTime
  require (on < now && now - on < 3600) "BIG45 stock ON time is outside the one-hour window"
  waitForCamera paths
  readRam "g1" g1
  writeFile (output "archive-path.txt") (output "g1" ++ "\n")
  readRam "preread" (bundle </> "preread-plan.json")
  readRam "log-map" (bundle </> "log-map-plan.json")
  case mode of
    Pre _ -> do
      runLogged (offlineChecker paths) ["check-body-b-stock-pre", g1, manifest, output "g1"] (output "stock-pre-receipt.json")
      script "conditions.txt" (bundle </> "session-conditions") ["check", bundle </> "conditions.json", output "preread"]
      script "log-map.txt" (bundle </> "session-conditions") ["log-map", "show", output "log-map"]
    Post _ before _ -> do
      let receipt = before </> "stock-pre-receipt.json"
      digest <- ReceiptDigest . T.pack <$> sha256File receipt
      preArchive <- trim <$> readFile (before </> "archive-path.txt")
      require (isAbsolute preArchive) "BIG45 precheck archive path must be absolute"
      runLogged (offlineChecker paths) ["check-body-b-stock-restoration", g1, manifest, receipt, T.unpack (case digest of ReceiptDigest d -> d), preArchive, output "g1"] (output "restoration.json")
      restorationBytes <- B.readFile (output "restoration.json")
      restoration <- either (throwIO . userError) pure (Aeson.eitherDecodeStrict' restorationBytes)
      require (restorationScope restoration == RestorationByteMatch && precheckDigest restoration == digest) "BIG45 stock restoration receipt mismatch"
      script "conditions.txt" (bundle </> "session-conditions") ["check", bundle </> "conditions.json", output "preread"]
      script "log-map.txt" (bundle </> "session-conditions") ["log-map", "compare", before </> "log-map", output "log-map"]
  readRam "settings" (settings </> "settings-plan.json")
  case mode of
    Pre _ -> pure ()
    Post _ before image -> case image of
      Just imageRead -> script "settings.txt" (big3 </> "settings-check.sh") [big3 </> "settings-menu-q.txt", imageRead, before </> "settings", output "settings"]
      Nothing -> script "settings.txt" (big3 </> "settings-check.sh") ["/dev/null", output "settings", before </> "settings", before </> "settings"]
  readRam "r0" (big1 </> "r0-stock-plan.json")
  script "r0.txt" (big1 </> "r0-check.sh") [output "r0", "nand"]
  readRam "tick" (big2 </> "tick-plan.json")
  end <- floor <$> getPOSIXTime
  script "tick.txt" (big2 </> "tick-check.sh") [output "tick", show on, show (end :: Integer)]
  readFile (output "tick.txt") >>= putStr
  putStrLn "ALL BIG45 STOCK READS DONE"
  where
    trim = dropWhileEnd isSpace . dropWhile isSpace
