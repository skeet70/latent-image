{-# LANGUAGE OverloadedStrings #-}
-- | @xm1-key-press-e2e@: for press-key controls, from one guest snapshot,
-- the FujiMod bridge's stock input stimulus (ADC key, GPIO key, sub-command
-- dial step or the physical shutter sequence) and the camera's press-key
-- operation through the emulated ff80 attach. An untraced pass requires both
-- to leave the same menu reading, UI input-consumer state and screen, and the
-- stimulus to change one of them; a traced pass requires both to reach
-- key_release_notification (0x006a1b40) with the gesture's codes, and
-- press-key's own calls, those returning to the bootstrap, to carry them on
-- core 0 to the router. Controls the bridge cannot drive (MOVIE, the
-- sub-command dial push and the main command dial) run press-key alone in
-- both passes and get the traced pass's press-key checks. An installed pass
-- runs ram-alloc, the experiment relink and ram-push of experiments/hello as
-- `ram-session experiment hello` does, then compares stock OK with press-key
-- menu-ok from the installed snapshot, reads the hook's HELLO counter after
-- each, and runs ram-unload after press-key.
module Main (main) where

import Control.Exception (IOException, bracket, catch, displayException)
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value (..), eitherDecodeStrict', encode, object, toJSON, (.=))
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (shiftL, (.|.))
import qualified Data.Aeson.Key as K
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.IORef
import Data.List (isPrefixOf, nub, tails)
import Data.Maybe (isJust)
import Data.Word (Word32, Word64)
import Emulation.ComposedUnit (bindComposedImage, composedPresentationSites)
import Emulation.EmulatorSlot (reexecInSlot, slotPolicyFromEnvironment)
import Emulation.PresentationSites (presentationSitesArguments)
import Emulation.ViewerRuntime (DefaultRuntime (..), Firmware (..), Workspace (..), require, resolve, stagedFirmwarePath)
import qualified Emulation.ViewerRuntime as Runtime
import Emulation.WatchObservation (Tick (..))
import EmulatorUsb hiding (CrawlKey (..))
import FujiAF.KeyPress
import FujiAF.RamPush (Address (..))
import qualified FujiAF.RamPush as R
import FujiAF.Transport (Clock (..), ensurePrivateDirectory, writePrivateBytes)
import FujiModPaths (fujimodRamPushBridge, fujimodRun)
import Numeric (readHex, showHex)
import qualified Data.Text as T
import System.Directory (canonicalizePath, doesDirectoryExist, doesFileExist, withCurrentDirectory)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath (splitDirectories, takeDirectory, takeFileName, (</>))
import System.IO (BufferMode (LineBuffering), hPutStrLn, hSetBuffering, stderr, stdout)

data Options = Options
  { optNand :: Maybe FilePath
  , optReceipt :: Maybe FilePath
  , optFirmware :: Maybe FilePath
  , optFresh :: Bool
  , optSdRamImage :: Maybe FilePath
  , optCommitted :: Bool
  , optComposed :: Maybe (FilePath, FilePath)
  }

usage :: String
usage = unlines
  [ "xm1-key-press-e2e --installed-nand NAND --receipt-output DIR [--firmware DAT] [--fresh-boot [--committed-nand] [--sd-ram-image FFBOOT]]"
  , "    [--composed-elf ELF --composed-publications JSON]"
  , "Boots the emulated X-M1 1.50 cardless to its ordinary-boot ff80 attach on the FujiMod bridge and,"
  , "per press-key control, compares the bridge's stock input stimulus with press-key from one snapshot."
  , "NAND must carry stored 0xf7 != 0. --committed-nand boots it as a committed NAND export with programmed"
  , "settings; --sd-ram-image swaps an SD-boot RAM image in at the ROM handoff (DAT then supplies only the NAND)."
  , "--composed-elf/--composed-publications name the composed bank the image carries, whose render-frame"
  , "presentation sites the bridge then admits. Inputs and the new DIR belong beneath private-data/."
  , "Holds one emulator slot. No camera or USB I/O."
  ]

parseOptions :: [String] -> IO Options
parseOptions = go (Options Nothing Nothing Nothing False Nothing False Nothing)
  where
    go options [] = pure options
    go options ("--installed-nand" : value : rest) = go options { optNand = Just value } rest
    go options ("--receipt-output" : value : rest) = go options { optReceipt = Just value } rest
    go options ("--firmware" : value : rest) = go options { optFirmware = Just value } rest
    go options ("--fresh-boot" : rest) = go options { optFresh = True } rest
    go options ("--committed-nand" : rest) = go options { optCommitted = True } rest
    go options ("--sd-ram-image" : value : rest) = go options { optSdRamImage = Just value } rest
    go options ("--composed-elf" : elf : "--composed-publications" : publications : rest) =
      go options { optComposed = Just (elf, publications) } rest
    go _ (argument : _) = ioError (userError ("unknown option or missing value: " ++ argument ++ "\n" ++ usage))

privateInput :: Workspace -> String -> Maybe FilePath -> IO FilePath
privateInput root label supplied = do
  input <- maybe (ioError (userError (label ++ " is required"))) pure supplied
  private <- canonicalizePath (resolve root "private-data")
  path <- canonicalizePath (resolve root input)
  exists <- doesFileExist path
  require (exists && splitDirectories private `isPrefixOf` splitDirectories path) (label ++ " must be a file beneath private-data/")
  pure path

freshReceipt :: Workspace -> Maybe FilePath -> IO FilePath
freshReceipt root supplied = do
  input <- maybe (ioError (userError "--receipt-output is required")) pure supplied
  private <- canonicalizePath (resolve root "private-data")
  let path = resolve root input
  parent <- canonicalizePath (takeDirectory path)
  require (splitDirectories private `isPrefixOf` splitDirectories parent && takeFileName path `notElem` ["", ".", ".."]) "--receipt-output must name a new directory beneath private-data/"
  let destination = parent </> takeFileName path
  exists <- (||) <$> doesDirectoryExist destination <*> doesFileExist destination
  require (not exists) "--receipt-output already exists"
  ensurePrivateDirectory destination
  pure destination

writeJson :: FilePath -> Value -> IO ()
writeJson path value = writePrivateBytes path (BL.toStrict (encode value) <> "\n")

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""

-- | The stock input a scenario compares press-key with. PhysicalShutter is
-- the bridge's shutter sequence: S1, S1 and S2, S1, then neither.
-- NoStimulus marks a control the bridge has no input for.
data Stimulus = BridgeKey String | PhysicalShutter | NoStimulus

stimulusInput :: Stimulus -> Maybe (Emulator -> IO Value)
stimulusInput stimulus = case stimulus of
  BridgeKey name -> Just (\emulator -> emulatorKey emulator defaultKeyTiming name)
  PhysicalShutter -> Just (\emulator -> emulatorBridgeCommand emulator (object ["command" .= String "shutter-sequence"]))
  NoStimulus -> Nothing

stimulusValue :: Stimulus -> Value
stimulusValue stimulus = case stimulus of
  BridgeKey name -> toJSON name
  PhysicalShutter -> String "shutter-sequence"
  NoStimulus -> Null

-- | One control: its receipt label, the stock stimulus and the stock
-- presses that bring the UI to where the control acts.
data Scenario = Scenario String Key Stimulus [String]

scenarios :: [Scenario]
scenarios =
  [ Scenario "menu-ok" KeyMenuOk (BridgeKey "ok") []
  , Scenario "down" KeyDown (BridgeKey "down") ["ok"]
  , Scenario "up" KeyUp (BridgeKey "up") ["ok", "down"]
  , Scenario "right" KeyRight (BridgeKey "right") ["ok"]
  , Scenario "left" KeyLeft (BridgeKey "left") ["ok", "right"]
  , Scenario "disp-back" KeyDispBack (BridgeKey "back") ["ok"]
  , Scenario "half-press" KeyHalfPress (BridgeKey "half-press") []
  , Scenario "up-shooting" KeyUp (BridgeKey "up") []
  , Scenario "down-shooting" KeyDown (BridgeKey "down") []
  , Scenario "left-shooting" KeyLeft (BridgeKey "left") []
  , Scenario "right-shooting" KeyRight (BridgeKey "right") []
  , Scenario "q" KeyQ (BridgeKey "q") []
  , Scenario "play" KeyPlay (BridgeKey "play") []
  , Scenario "fn" KeyFn (BridgeKey "fn") []
  , Scenario "shutter" KeyShutter PhysicalShutter []
  , Scenario "subdial-left" KeySubdialLeft (BridgeKey "dial-left") ["q"]
  , Scenario "subdial-right" KeySubdialRight (BridgeKey "dial-right") ["q"]
  , Scenario "movie" KeyMovie NoStimulus []
  , Scenario "subdial-push" KeySubdialPush NoStimulus []
  , Scenario "dial-up" KeyDialUp NoStimulus []
  , Scenario "dial-down" KeyDialDown NoStimulus []
  ]

-- | The firmware's current menu node id, setting id and cursor, and the UI
-- input-consumer state word.
data Observation = Observation { observedMenu :: Maybe (Word32, Word32, Word32), observedConsumer :: Word32 } deriving (Eq, Show)

currentMenu, inputConsumer :: Word32
currentMenu = 0x009571d0
inputConsumer = 0x01467778

readWord :: Emulator -> Word32 -> Int -> IO Word32
readWord emulator address width = B.foldr (\byte rest -> fromIntegral byte .|. rest `shiftL` 8) 0 <$> emulatorReadMemory emulator address width

observe :: Emulator -> IO Observation
observe emulator = do
  pointer <- readWord emulator currentMenu 4
  menu <- if pointer == 0 then pure Nothing else do
    node <- readWord emulator pointer 4
    setting <- readWord emulator (pointer + 8) 4
    cursor <- readWord emulator (currentMenu + 8) 4
    pure (Just (node, setting, cursor))
  Observation menu <$> readWord emulator inputConsumer 2

observationValue :: Observation -> Value
observationValue (Observation menu consumer) = object
  [ "menu" .= fmap (\(node, setting, cursor) -> object ["menu_id" .= node, "setting_id" .= setting, "cursor" .= cursor]) menu
  , "input_consumer" .= consumer ]

-- | Board ticks per millisecond of the FujiMod X-M1 run document's 12 MHz clock.
ticksPerMillisecond :: Word64
ticksPerMillisecond = 12000

-- | A session clock whose pause runs the guest for the paused time in 10 ms steps.
guestClock :: Emulator -> IO Clock
guestClock emulator = do
  tick <- newIORef (1000000000 :: Word64)
  pure (TimedClock (atomicModifyIORef' tick (\n -> (n + 1000, n))) (\ms -> do
    forM_ [1 .. (ms + 9) `div` 10] $ \_ -> emulatorIdleTicks emulator (Tick (10 * ticksPerMillisecond))
    modifyIORef' tick (+ fromIntegral ms * 1000000)))

-- | Runs the guest for the given board-tick milliseconds in 10 ms steps.
-- Both arms read the UI 300 ms after their input, while a half-press still
-- holds its consumer state, and capture the screen 1,000 ms after it, once
-- the shooting menu's ISO pop-up has finished drawing after press-key's
-- release.
settle :: Emulator -> Int -> IO ()
settle emulator ms = forM_ [1 .. ms `div` 10] $ \_ -> emulatorIdleTicks emulator (Tick (10 * ticksPerMillisecond))

eventSite, notificationSite, routerTaskSite, routerCodeSite :: String
eventSite = "key-release-event"
notificationSite = "key-release-notification"
routerTaskSite = "router-sending-task"
routerCodeSite = "router-input-code"

entrySite :: Entry -> String
entrySite KeyReleaseEvent = eventSite
entrySite KeyReleaseNotification = notificationSite

entryName :: Entry -> String
entryName KeyReleaseEvent = "key_release_event"
entryName KeyReleaseNotification = "key_release_notification"

-- | The return address of the bootstrap's BLEQ at 0x01469b30.
bootstrapReturn :: Word32
bootstrapReturn = 0x01469b34

-- | device_notification_router has the current task from dispatch_current_task
-- in r0 at 0x0072b22c and the notification's input code in r3 at 0x0072b26c;
-- a code hit pairs with the latest task hit on its core. A read through r4 at
-- the first site stopped the bridge for the S1 stimulus's packet at
-- 0x70001f70 (no physical bus memory), so neither site reads memory.
routerTaskAddress, routerCodeAddress :: Word32
routerTaskAddress = 0x0072b22c
routerCodeAddress = 0x0072b26c

-- | The UI pass arms no trace site. Arming one starts the bridge's keepalive,
-- which presses the sub-command dial push every fixed number of ff80
-- transfers (fujimod-xm1 ff80.rs Ff80::transfer), so only the code pass sees
-- those presses.
data Pass = UiPass | CodePass deriving (Eq)

passName :: Pass -> String
passName UiPass = "ui"
passName CodePass = "codes"

-- | KEY_CMDL_PUSH and its release, the keepalive's input codes.
keepaliveCodes :: [Word32]
keepaliveCodes = [0x2b, 0xab]

-- | Guest instructions per millisecond of the UI's software timers, from the
-- 2,700 ms MENU/OK long-press timer (armed at 0x00d0bc3c with 0xa8c, expiry
-- FUN_00d0a978) spanning 59,507,924 instructions in this bridge
-- (reports/key-press-injection.md section 4).
uiTimerInstructionsPerMs :: Integer
uiTimerInstructionsPerMs = 22040

-- | One press-key call, a traced entry returning to the bootstrap, and what
-- followed it on its core: the code of the next key_release_notification
-- entry (the call itself when it entered there), then the sending task and
-- code of the next router message.
data Chain = Chain
  { chainCode :: Word32, chainSite :: String, chainCore :: Int, chainInstructions :: Integer
  , chainNotified :: Maybe Word32, chainRouted :: Maybe (Word32, Word32) }

chains :: [TraceHit] -> [Chain]
chains hits =
  [ Chain (traceR0 hit) (traceSite hit) (traceCore hit) (traceInstructions hit) notified (routed afterNotification)
  | (hit, rest) <- zip hits (drop 1 (tails hits))
  , traceLr hit == Just bootstrapReturn, traceSite hit `elem` [eventSite, notificationSite]
  , let onCore = filter ((== traceCore hit) . traceCore) rest
        (notified, afterNotification)
          | traceSite hit == notificationSite = (Just (traceR0 hit), onCore)
          | otherwise = case break ((== notificationSite) . traceSite) onCore of
              (_, next : after) -> (Just (traceR0 next), after)
              _ -> (Nothing, []) ]
  where
    routed later = case break ((== routerCodeSite) . traceSite) later of
      (before, code : _) -> case [traceR0 task | task <- reverse before, traceSite task == routerTaskSite] of
        task : _ -> Just (task, traceR3 code)
        [] -> Nothing
      _ -> Nothing

-- | Every router message as (sending task, input code); a code hit pairs
-- with the latest task hit on its core.
routerMessages :: [TraceHit] -> [(Word32, Word32)]
routerMessages = go []
  where
    go _ [] = []
    go tasks (hit : rest)
      | traceSite hit == routerTaskSite = go ((traceCore hit, traceR0 hit) : tasks) rest
      | traceSite hit == routerCodeSite, Just task <- lookup (traceCore hit) tasks = (task, traceR3 hit) : go tasks rest
      | otherwise = go tasks rest

chainValue :: Chain -> Value
chainValue chain = object
  [ "code" .= hex (chainCode chain), "entry" .= chainSite chain, "core" .= chainCore chain
  , "instructions" .= chainInstructions chain, "notified" .= fmap hex (chainNotified chain)
  , "sending_task" .= fmap (hex . fst) (chainRouted chain), "routed_code" .= fmap (hex . snd) (chainRouted chain) ]

-- | The SHA-256 of the captured scanout planes.
screenDigest :: Value -> Maybe T.Text
screenDigest (Object capture)
  | Just (Object evidence) <- KM.lookup "scanout_evidence" capture
  , Just (Object source) <- KM.lookup "source_bytes" evidence
  , Just (String digest) <- KM.lookup "sha256" source = Just digest
screenDigest _ = Nothing

data Arm = Arm
  { armObservation :: Observation, armScreen :: Maybe T.Text
  -- | Codes key_release_notification was entered with, keepalive presses included.
  , armNotified :: [Word32]
  , armChains :: [Chain]
  , armRecord :: Value }

armFrom :: Emulator -> Pass -> String -> Int -> Value -> IO Arm
armFrom emulator pass label start reply = do
  settle emulator 300
  observation <- observe emulator
  settle emulator 700
  capture <- emulatorCapture emulator label
  hits <- case pass of
    UiPass -> pure []
    CodePass -> snd <$> emulatorTraceHits emulator start
  let notified = [ traceR0 hit | hit <- hits, traceSite hit == notificationSite ]
      own = chains hits
  pure (Arm observation (screenDigest capture) notified own (object
    [ "observation" .= observationValue observation
    , "key_release_event_codes" .= [ hex (traceR0 hit) | hit <- hits, traceSite hit == eventSite ]
    , "key_release_notification_codes" .= map hex notified
    , "router_messages" .= [ object ["sending_task" .= hex task, "code" .= hex code] | (task, code) <- routerMessages hits ]
    , "press_key_calls" .= map chainValue own
    , "reply" .= reply, "capture" .= capture ]))

-- | Every arm starts from a restore of the snapshot taken after the setup presses.
runScenario :: Emulator -> FilePath -> Pass -> Scenario -> IO (Bool, Value)
runScenario emulator receipt pass (Scenario label key stimulus setup) = do
  let directory = receipt </> passName pass </> label
      codes = map inputCodeWord (keyCodes key)
      entry = gestureEntry (gesture key)
      pre = SnapshotName ("pre-" ++ label)
      armLabel suffix = passName pass ++ "-" ++ label ++ "-" ++ suffix
      hitTotal = case pass of
        UiPass -> pure 0
        CodePass -> emulatorTraceHitTotal emulator
  ensurePrivateDirectory (receipt </> passName pass)
  ensurePrivateDirectory directory
  _ <- emulatorSnapshotRestore emulator (SnapshotName "base")
  setupReplies <- forM setup (emulatorKey emulator defaultKeyTiming)
  emulatorSnapshotSave emulator pre
  before <- observe emulator
  beforeCapture <- emulatorCapture emulator (armLabel "before")
  stimulusArm <- forM (stimulusInput stimulus) $ \input -> do
    _ <- emulatorSnapshotRestore emulator pre
    start <- hitTotal
    reply <- input emulator
    armFrom emulator pass (armLabel "stimulus") start reply
  _ <- emulatorSnapshotRestore emulator pre
  injectedStart <- hitTotal
  clock <- guestClock emulator
  let session = directory </> "press-key"
  ensurePrivateDirectory session
  outcome <- runKeyPress key defaultHold clock (emulatorUsbApi emulator) session
  injectedArm <- armFrom emulator pass (armLabel "press-key") injectedStart (toJSON (keyPressResultLine key defaultHold outcome))
  emulatorSnapshotDrop emulator pre
  let own = armChains injectedArm
      senders = nub [ task | Just (task, _) <- map chainRouted own ]
      withoutKeepalive = filter (`notElem` keepaliveCodes)
      spanMs = case own of
        first : _ : _ -> Just ((chainInstructions (last own) - chainInstructions first) `div` uiTimerInstructionsPerMs)
        _ -> Nothing
      completed = case outcome of
        KeyPressed _ -> True
        _ -> False
      changed arm = armObservation arm /= before || armScreen arm /= screenDigest beforeCapture
      pressKeyChecks =
        [ ("press-key called " ++ entryName entry ++ " with the gesture's codes on core 0"
          , map chainCode own == codes && all ((== entrySite entry) . chainSite) own && all ((== 0) . chainCore) own)
        , ("each press-key call reached key_release_notification and the router with its code from one sending task"
          , and [ chainNotified chain == Just (chainCode chain) && fmap snd (chainRouted chain) == Just (chainCode chain) | chain <- own ]
            && length senders == 1) ]
        ++ [ ("press-key's events entered within the gesture's bound in UI-timer time", maybe False (< toInteger (gestureBoundMs key)) spanMs)
           | keyHolds key ]
      checks = ("press-key completed", completed) : case (pass, stimulusArm) of
        (UiPass, Just stock) ->
          [ ("stock stimulus changed the UI reading or the screen", changed stock)
          , ("press-key left the stock stimulus's UI reading", armObservation injectedArm == armObservation stock)
          , ("press-key left the stock stimulus's screen", isJust (armScreen stock) && armScreen injectedArm == armScreen stock) ]
        (UiPass, Nothing) -> []
        (CodePass, Just stock) ->
          [ ("stock stimulus reached key_release_notification with the gesture's codes", withoutKeepalive (armNotified stock) == codes)
          , ("press-key reached key_release_notification with the stock stimulus's codes besides keepalive presses"
            , withoutKeepalive (armNotified injectedArm) == withoutKeepalive (armNotified stock)) ]
          ++ pressKeyChecks
        (CodePass, Nothing) -> pressKeyChecks
      passed = all snd checks
      record = object
        [ "pass" .= passName pass, "label" .= label, "key" .= keyName key, "stimulus" .= stimulusValue stimulus
        , "setup" .= setup, "setup_replies" .= setupReplies
        , "codes" .= map hex codes, "entry" .= entryName entry
        , "hold_ms" .= (if keyHolds key then Just (holdMilliseconds defaultHold) else Nothing)
        , "before" .= observationValue before, "before_capture" .= beforeCapture
        , "stock_stimulus" .= fmap armRecord stimulusArm, "press_key" .= armRecord injectedArm
        , "press_key_changed_ui_reading_or_screen" .= changed injectedArm
        , "press_key_sending_task" .= (case (pass, senders) of (CodePass, [task]) -> toJSON (hex task); _ -> Null)
        , "press_key_ui_timer_span_ms" .= spanMs
        , "checks" .= object [ K.fromString check .= value | (check, value) <- checks ]
        , "passed" .= passed ]
  writeJson (directory </> "scenario.json") record
  putStrLn (passName pass ++ " " ++ label ++ ": " ++ case (passed, stimulusArm) of
    (False, _) -> "MISMATCH " ++ show [check | (check, False) <- checks]
    (True, Just _) -> "matches the stock stimulus"
    (True, Nothing) -> "press-key completed; no stock stimulus")
  pure (passed, record)

-- | The developer experiment of the installed pass; it hooks the dispatcher
-- 0x00bfb028 and counts its entries in the HELLO static.
installedExperiment :: String
installedExperiment = "hello"

bytesHex :: B.ByteString -> String
bytesHex = concatMap (\byte -> let digits = showHex byte "" in replicate (2 - length digits) '0' ++ digits) . B.unpack

-- | Every RAM word press-key's preflight reads, as hex, by name. Every one but
-- the output descriptor must hold a fixed value; the stock query callback
-- rewrites the descriptor on ff80 queries, and press-key restores what it read.
pressKeyWords :: Emulator -> IO [(String, String)]
pressKeyWords emulator = forM regions $ \(label, address, count) -> (,) label . bytesHex <$> emulatorReadMemory emulator address count
  where
    regions =
      [ ("callback_table_pointer", unAddress R.callbackTablePointerAddress, 4), ("callback_slot", unAddress R.callbackSlotAddress, 4)
      , ("key_notification_sink", unAddress keyNotificationSink, 4), ("device_notification_callback", unAddress deviceNotificationCallback, 4)
      , ("query_output_descriptor", unAddress R.queryOutputAddress, 8) ]
      ++ [ (pathEntryName entry, unAddress (pathEntryAddress entry), 8) | entry <- keyPathEntries ]

requiredWords :: [(String, String)] -> [(String, String)]
requiredWords = filter ((/= "query_output_descriptor") . fst)

symbolIn :: String -> B.ByteString -> Either String Word32
symbolIn name document = case eitherDecodeStrict' document of
  Right (Object fields)
    | Just (Object symbols) <- KM.lookup "symbols" fields
    , Just (String text) <- KM.lookup (K.fromString name) symbols
    , '0' : 'x' : digits <- T.unpack text
    , [(value, "")] <- readHex digits -> Right value
  _ -> Left ("experiment.json names no " ++ name)

-- | HELLO's call count, the word after its magic.
helloCalls :: B.ByteString -> Word32
helloCalls bytes = B.foldr (\byte rest -> fromIntegral byte .|. rest `shiftL` 8) 0 (B.take 4 (B.drop 4 bytes))

-- | The relink runs from `workspace`, the root `ram-session` resolves
-- experiments/NAME and the stock decodes against.
runInstalled :: Emulator -> FilePath -> FilePath -> IO (Bool, Value)
runInstalled emulator workspace receipt = do
  let directory = receipt </> "installed"
      allocDirectory = directory </> "alloc"
      linkDirectory = directory </> "link"
      pushDirectory = directory </> "push"
      unloadDirectory = directory </> "unload"
      pressDirectory = directory </> "press-key"
      payload = R.experimentPayload installedExperiment
      api = emulatorUsbApi emulator
      installedSnapshot = SnapshotName "installed"
      failWith phase outcome = ioError (userError ("installed pass " ++ phase ++ ": " ++ show outcome))
  mapM_ ensurePrivateDirectory [directory, allocDirectory, linkDirectory, pushDirectory, unloadDirectory, pressDirectory]
  _ <- emulatorSnapshotRestore emulator (SnapshotName "base")
  stockWords <- pressKeyWords emulator
  allocated <- emulatedClock >>= \clock -> R.runRamAlloc (R.payloadAllocationSize payload) clock api allocDirectory
  statePath <- case allocated of
    R.RamAllocated path -> pure path
    other -> failWith "ram-alloc" other
  retained <- R.readRetainedAllocation statePath
  relinker <- R.runfilesRelinker payload
  withCurrentDirectory workspace $ R.withRelinkedBuildUsing relinker R.EnforceAllowlist (R.allocBase (R.retainedAllocation retained)) $ \built ->
    forM_ ["runtime.bin", "ram-push-manifest.json", "experiment.json"] $ \name ->
      B.readFile (R.pinnedDirectory built </> name) >>= writePrivateBytes (linkDirectory </> name)
  manifest <- R.readRamPushManifest (linkDirectory </> "ram-push-manifest.json")
  hello <- B.readFile (linkDirectory </> "experiment.json") >>= either (ioError . userError) pure . symbolIn "HELLO"
  pushed <- emulatedClock >>= \clock -> R.runRamPushWith R.xm1PeerCacheAvailability R.NoRamPushObserver (R.retainedAllocation retained) manifest clock api pushDirectory
  pushState <- case pushed of
    R.RamPushInstalled path -> R.readRamPushState path
    other -> failWith "ram-push" other
  installedWords <- pressKeyWords emulator
  emulatorSnapshotSave emulator installedSnapshot
  helloInstalled <- emulatorReadMemory emulator hello 28
  before <- observe emulator
  stimulusReply <- emulatorKey emulator defaultKeyTiming "ok"
  stimulusArm <- armFrom emulator UiPass "installed-menu-ok-stimulus" 0 stimulusReply
  helloStimulus <- emulatorReadMemory emulator hello 28
  _ <- emulatorSnapshotRestore emulator installedSnapshot
  clock <- guestClock emulator
  outcome <- runKeyPress KeyMenuOk defaultHold clock api pressDirectory
  pressArm <- armFrom emulator UiPass "installed-menu-ok-press-key" 0 (toJSON (keyPressResultLine KeyMenuOk defaultHold outcome))
  helloPress <- emulatorReadMemory emulator hello 28
  pressWords <- pressKeyWords emulator
  publications <- forM (R.statePublications pushState) $ \publication -> do
    current <- readWord emulator (unAddress (R.publicationAddress publication)) 4
    pure (publication, current)
  unloaded <- emulatedClock >>= \unloadClock -> R.runRamUnloadWith R.xm1PeerCacheAvailability pushState unloadClock api unloadDirectory
  unloadWords <- pressKeyWords emulator
  emulatorSnapshotDrop emulator installedSnapshot
  let completed = case outcome of
        KeyPressed _ -> True
        _ -> False
      checks =
        [ ("ram-push left every word press-key requires at its value before the install", requiredWords installedWords == requiredWords stockWords)
        , ("stock OK after the install changed the UI", armObservation stimulusArm /= before)
        , ("the installed hook counted the stock OK", helloCalls helloStimulus > helloCalls helloInstalled)
        , ("press-key completed with the experiment installed", completed)
        , ("press-key left the stock stimulus's UI state", armObservation pressArm == armObservation stimulusArm)
        , ("the installed hook counted press-key's OK", helloCalls helloPress > helloCalls helloInstalled)
        , ("press-key left every word it reads and every installed publication as it found them"
          , pressWords == installedWords && and [ current == R.unWordValue (R.publicationNew publication) | (publication, current) <- publications ])
        , ("ram-unload completed after press-key", unloaded == R.RamUnloaded)
        , ("ram-unload left every word press-key requires at its value before the install", requiredWords unloadWords == requiredWords stockWords) ]
      passed = all snd checks
      wordsValue entries = object [ K.fromString label .= value | (label, value) <- entries ]
      record = object
        [ "pass" .= String "installed", "experiment" .= installedExperiment
        , "allocation_base" .= hex (unAddress (R.allocBase (R.retainedAllocation retained)))
        , "manifest_sha256" .= R.manifestDigest manifest, "runtime_sha256" .= R.runtimeDigest manifest
        , "publications" .= [ object [ "address" .= hex (unAddress (R.publicationAddress publication))
                                     , "old" .= hex (R.unWordValue (R.publicationOld publication))
                                     , "new" .= hex (R.unWordValue (R.publicationNew publication))
                                     , "after_press_key" .= hex current ] | (publication, current) <- publications ]
        , "hello_symbol" .= hex hello
        , "hello_installed" .= bytesHex helloInstalled, "hello_after_stock_ok" .= bytesHex helloStimulus, "hello_after_press_key" .= bytesHex helloPress
        , "hook_calls" .= object [ "installed" .= helloCalls helloInstalled, "after_stock_ok" .= helloCalls helloStimulus, "after_press_key" .= helloCalls helloPress ]
        , "dispatcher_arguments_match" .= (B.drop 8 helloStimulus == B.drop 8 helloPress)
        , "press_key_words" .= object [ "stock" .= wordsValue stockWords, "installed" .= wordsValue installedWords
                                      , "after_press_key" .= wordsValue pressWords, "after_unload" .= wordsValue unloadWords ]
        , "before" .= observationValue before
        , "stock_stimulus" .= armRecord stimulusArm, "press_key" .= armRecord pressArm
        , "unload" .= show unloaded
        , "checks" .= object [ K.fromString label .= value | (label, value) <- checks ]
        , "passed" .= passed ]
  writeJson (directory </> "scenario.json") record
  putStrLn ("installed menu-ok: " ++ (if passed then "matches the stock stimulus with the experiment installed" else "MISMATCH " ++ show [label | (label, False) <- checks]))
  pure (passed, record)

run :: Options -> IO ()
run options = do
  hSetBuffering stdout LineBuffering
  arguments <- getArgs
  policy <- slotPolicyFromEnvironment
  reexecInSlot policy arguments
  root@(Workspace workspace) <- Runtime.workspace Nothing
  nand <- privateInput root "--installed-nand" (optNand options)
  require (optFresh options || not (optCommitted options) && optSdRamImage options == Nothing)
    "--committed-nand and --sd-ram-image require --fresh-boot"
  sdImage <- traverse (privateInput root "--sd-ram-image" . Just) (optSdRamImage options)
  presentation <- case optComposed options of
    Nothing -> pure []
    Just (elf, publications) -> do
      elfBytes <- B.readFile (resolve root elf)
      publicationsBytes <- B.readFile (resolve root publications)
      either (ioError . userError . ("composed image: " ++)) (pure . presentationSitesArguments . composedPresentationSites)
        (bindComposedImage elfBytes publicationsBytes)
  receipt <- freshReceipt root (optReceipt options)
  (Runtime.Runtime destination, _) <- Runtime.stageFujiModRuntime root Nothing (UniqueRuntime "xm1-key-press-e2e") (Firmware <$> optFirmware options)
  let bridgeArguments =
        [ "--run", fujimodRun, "--boot-rom", destination </> Runtime.stagedRomPath
        , "--installed-dat", stagedFirmwarePath ]
        ++ (if optCommitted options then ["--committed-nand", nand, "--programmed-settings"] else ["--adjustment-nand", nand])
        ++ [ "--output", receipt </> "bridge"
        , "--ram-push-checkpoints", workspace </> "private-data/emulator-checkpoints/xm1-ram-push-fujimod" ]
        ++ ["--fresh-boot" | optFresh options]
        ++ maybe [] (\image -> ["--sd-ram-image", image]) sdImage
        ++ presentation
  results <- bracket (startEmulator fujimodRamPushBridge destination bridgeArguments (\_ -> pure (Nothing, ()))) (\(emulator, _, _) -> stopEmulator emulator) $ \(emulator, start, ()) -> do
    putStrLn ("emulator start: " ++ show (bootStart start))
    sink <- readWord emulator (unAddress keyNotificationSink) 4
    router <- readWord emulator (unAddress deviceNotificationCallback) 4
    require (sink == keyNotificationDispatcher && router == deviceNotificationRouter)
      ("the attached guest's key notification cells read " ++ hex sink ++ " and " ++ hex router)
    emulatorSnapshotSave emulator (SnapshotName "base")
    uiOutcomes <- forM scenarios (runScenario emulator receipt UiPass)
    installedOutcome <- runInstalled emulator workspace receipt `catch` \(failure :: IOException) -> do
      putStrLn ("installed menu-ok: refused: " ++ displayException failure)
      _ <- emulatorSnapshotRestore emulator (SnapshotName "base")
      pure (False, object ["pass" .= String "installed", "error" .= displayException failure, "passed" .= False])
    emulatorTraceSitesReading emulator
      [ (unAddress keyEventEntry, eventSite, []), (unAddress keyNotificationEntry, notificationSite, [])
      , (routerTaskAddress, routerTaskSite, []), (routerCodeAddress, routerCodeSite, []) ]
    codeOutcomes <- forM scenarios (runScenario emulator receipt CodePass)
    pure (start, sink, router, uiOutcomes ++ [installedOutcome] ++ codeOutcomes)
  let (start, sink, router, outcomes) = results
      passed = all fst outcomes
  writeJson (receipt </> "result.json") (object
    [ "schema" .= (2 :: Int)
    , "scope" .= String "emulated X-M1 1.50 cardless ordinary-boot ff80 attach on the FujiMod RAM-push bridge; stock input stimulus against press-key from one guest snapshot per control the bridge drives, press-key's codes alone for MOVIE, the sub-command dial push and the main command dial, and menu-ok with experiments/hello installed by ram-push"
    , "emulator_start" .= startRecord start
    , "key_notification_sink" .= hex sink, "device_notification_callback" .= hex router
    , "bootstraps" .= object [ K.fromString (entryName KeyReleaseEvent) .= bytesHex keyEventBootstrapBytes
                             , K.fromString (entryName KeyReleaseNotification) .= bytesHex keyNotificationBootstrapBytes ]
    , "scenarios" .= map snd outcomes, "passed" .= passed ])
  putStrLn ("key-press e2e: " ++ receipt </> "result.json")
  unless passed (ioError (userError "press-key differed from the stock stimulus for at least one control"))

main :: IO ()
main = (getArgs >>= \arguments -> if arguments == ["--help"] then putStr usage else parseOptions arguments >>= run)
  `catch` \problem -> hPutStrLn stderr (displayException (problem :: IOException)) >> exitFailure
