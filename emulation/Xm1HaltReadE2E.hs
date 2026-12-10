{-# LANGUAGE OverloadedStrings #-}
-- | @xm1-halt-read-e2e@: a halt control on the FujiMod RAM-push bridge. Boots an SD RAM image and its composed bank
-- from a committed NAND with a run document and card, presses KEY with the bridge's stock stimulus, captures the screen
-- once per board-tick second for SECONDS seconds with a PROBE key pressed halfway, and then runs the camera's
-- @read-ram@ over the bridge's endpoint transport with PLAN (the vendor read path the camera tool uses on the body),
-- into RECEIPT/read-ram/ram. Each step records its failure instead of stopping the next.
module Main (main) where

import Control.Exception (SomeException, bracket, displayException, try)
import Control.Monad (forM)
import Data.Aeson (Value (..), encode, object, (.=))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (isPrefixOf)
import Data.Word (Word64)
import Emulation.ComposedUnit (bindComposedImage, composedPresentationSites)
import Emulation.EmulatorSlot (reexecInSlot, slotPolicyFromEnvironment)
import Emulation.PresentationSites (presentationSitesArguments)
import Emulation.ViewerRuntime (DefaultRuntime (..), Firmware (..), Workspace (..), require, resolve, stagedFirmwarePath)
import qualified Emulation.ViewerRuntime as Runtime
import Emulation.WatchObservation (Tick (..))
import EmulatorUsb (Emulator, EmulatorStart (..), defaultKeyTiming, emulatedClock, emulatorCapture, emulatorIdleTicks, emulatorKey, emulatorUsbApi, startEmulator, stopEmulator)
import FujiAF.PlanDocument (readRoutePlanFile)
import FujiAF.ReadRam (mkRamWatch, runReadRam, singlePass)
import FujiAF.Transport (ensurePrivateDirectory)
import FujiModPaths (fujimodRamPushBridge)
import System.Directory (canonicalizePath, doesDirectoryExist, doesFileExist)
import System.Environment (getArgs)
import System.FilePath (splitDirectories, (</>))
import System.IO (BufferMode (LineBuffering), hSetBuffering, stdout)

data Options = Options
  { optNand, optReceipt, optFirmware, optSdRamImage, optRunDocument, optCard, optPlan :: Maybe FilePath
  , optComposed :: Maybe (FilePath, FilePath)
  , optKey, optProbe :: String
  , optSeconds :: Int
  }

usage :: String
usage = unlines
  [ "xm1-halt-read-e2e --installed-nand NAND --sd-ram-image FFBOOT --composed-elf ELF --composed-publications JSON"
  , "    --fujimod-run-document RUN --sd-card-image CARD --plan PLAN --receipt-output DIR [--firmware DAT]"
  , "    [--key KEY] [--probe KEY] [--seconds N]"
  , "Boots FFBOOT's bank fresh from the committed NAND, presses KEY (default q) with the bridge's stock stimulus,"
  , "captures the screen once per board-tick second for N seconds (default 6) with PROBE (default menu) pressed"
  , "halfway, then reads PLAN's windows with read-ram over the bridge's endpoint transport into DIR/read-ram."
  , "Inputs and the new DIR belong beneath private-data/. Holds one emulator slot. No camera or USB I/O."
  ]

parseOptions :: [String] -> Either String Options
parseOptions = go (Options Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing "q" "menu" 6)
  where
    go o [] = Right o
    go o ("--installed-nand" : v : rest) = go o { optNand = Just v } rest
    go o ("--receipt-output" : v : rest) = go o { optReceipt = Just v } rest
    go o ("--firmware" : v : rest) = go o { optFirmware = Just v } rest
    go o ("--sd-ram-image" : v : rest) = go o { optSdRamImage = Just v } rest
    go o ("--fujimod-run-document" : v : rest) = go o { optRunDocument = Just v } rest
    go o ("--sd-card-image" : v : rest) = go o { optCard = Just v } rest
    go o ("--plan" : v : rest) = go o { optPlan = Just v } rest
    go o ("--composed-elf" : elf : "--composed-publications" : publications : rest) = go o { optComposed = Just (elf, publications) } rest
    go o ("--key" : v : rest) = go o { optKey = v } rest
    go o ("--probe" : v : rest) = go o { optProbe = v } rest
    go o ("--seconds" : v : rest) | [(n, "")] <- reads v, n > 0 = go o { optSeconds = n } rest
    go _ (argument : _) = Left ("unknown option or missing value: " ++ argument ++ "\n" ++ usage)

privateInput :: Workspace -> String -> Maybe FilePath -> IO FilePath
privateInput root label supplied = do
  input <- maybe (ioError (userError (label ++ " is required"))) pure supplied
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root input)
  exists <- doesFileExist path
  require (exists && splitDirectories private `isPrefixOf` splitDirectories path) (label ++ " must be a file beneath private-data/")
  pure path

-- | Board ticks per millisecond of the FujiMod X-M1 run document's 12 MHz clock.
ticksPerMillisecond :: Word64
ticksPerMillisecond = 12000

settle :: Emulator -> Int -> IO ()
settle emulator ms = mapM_ (\_ -> emulatorIdleTicks emulator (Tick (10 * ticksPerMillisecond))) [1 .. ms `div` 10]

-- | A step's reply, or its failure as text.
attempt :: IO Value -> IO Value
attempt action = either (\e -> object ["error" .= displayException (e :: SomeException)]) id <$> try action

run :: Options -> IO ()
run options = do
  hSetBuffering stdout LineBuffering
  arguments <- getArgs
  policy <- slotPolicyFromEnvironment
  reexecInSlot policy arguments
  root@(Workspace workspace) <- Runtime.workspace Nothing
  nand <- privateInput root "--installed-nand" (optNand options)
  sdImage <- privateInput root "--sd-ram-image" (optSdRamImage options)
  document <- privateInput root "--fujimod-run-document" (optRunDocument options)
  card <- privateInput root "--sd-card-image" (optCard options)
  planPath <- privateInput root "--plan" (optPlan options)
  (elf, publications) <- maybe (ioError (userError "--composed-elf and --composed-publications are required")) pure (optComposed options)
  elfBytes <- B.readFile (resolve root elf)
  publicationsBytes <- B.readFile (resolve root publications)
  presentation <- either (ioError . userError . ("composed image: " ++)) (pure . presentationSitesArguments . composedPresentationSites)
    (bindComposedImage elfBytes publicationsBytes)
  windows <- readRoutePlanFile planPath
  watch <- either (ioError . userError) pure (mkRamWatch windows singlePass)
  receipt <- maybe (ioError (userError "--receipt-output is required")) (pure . resolve root) (optReceipt options)
  existing <- doesDirectoryExist receipt
  require (not existing) "--receipt-output must be a new directory"
  ensurePrivateDirectory receipt
  (Runtime.Runtime destination, _) <- Runtime.stageFujiModRuntime root Nothing (UniqueRuntime "xm1-halt-read-e2e") (Firmware <$> optFirmware options)
  let bridgeArguments =
        [ "--run", document, "--sd-card-image", card, "--boot-rom", destination </> Runtime.stagedRomPath
        , "--installed-dat", stagedFirmwarePath, "--committed-nand", nand, "--programmed-settings"
        , "--output", receipt </> "bridge"
        , "--ram-push-checkpoints", workspace </> "private-data/emulator-checkpoints/xm1-ram-push-fujimod"
        , "--fresh-boot", "--sd-ram-image", sdImage ]
        ++ presentation
      half = optSeconds options `div` 2
  record <- bracket (startEmulator fujimodRamPushBridge destination bridgeArguments (\_ -> pure (Nothing, ()))) (\(emulator, _, _) -> stopEmulator emulator) $ \(emulator, start, ()) -> do
    putStrLn ("emulator start: " ++ show (bootStart start))
    before <- attempt (emulatorCapture emulator "halt-before")
    reply <- attempt (emulatorKey emulator defaultKeyTiming (optKey options))
    putStrLn ("key " ++ optKey options ++ ": " ++ show (encode reply))
    let second n = do
          settle emulator 1000
          capture <- attempt (emulatorCapture emulator ("halt-after-" ++ show n))
          probe <- if n == half then Just <$> attempt (emulatorKey emulator defaultKeyTiming (optProbe options)) else pure Nothing
          pure (object ["second" .= n, "capture" .= capture, "probe" .= probe])
    seconds <- forM [1 .. optSeconds options] second
    let readDirectory = receipt </> "read-ram"
    ensurePrivateDirectory readDirectory
    readResult <- attempt (do
      clock <- emulatedClock
      requests <- runReadRam watch clock (emulatorUsbApi emulator) readDirectory
      pure (object ["requests" .= requests, "windows" .= length windows]))
    putStrLn ("read-ram: " ++ show (encode readResult))
    pure (object
      [ "schema" .= (1 :: Int)
      , "scope" .= String "emulated X-M1 1.50 SD RAM image with its composed bank on the FujiMod RAM-push bridge: one key with the bridge's stock stimulus, screen captures per board-tick second with a probe key halfway, then read-ram over the endpoint transport"
      , "emulator_start" .= show (bootStart start)
      , "run_document" .= document, "sd_card_image" .= card, "plan" .= planPath
      , "key" .= optKey options, "key_reply" .= reply, "probe_key" .= optProbe options
      , "before" .= before, "seconds" .= seconds, "read_ram" .= readResult ])
  BL.writeFile (receipt </> "result.json") (encode record)
  putStrLn ("halt-read e2e: " ++ receipt </> "result.json")

main :: IO ()
main = getArgs >>= \arguments -> if arguments == ["--help"] then putStr usage else either (ioError . userError) run (parseOptions arguments)
