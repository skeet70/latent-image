{-# LANGUAGE OverloadedStrings #-}
-- | @xm1-halt-read-e2e@: one boot of an SD RAM image and its composed bank on the FujiMod RAM-push bridge, driven by a
-- list of actions, with the heap break (0x829a08) read after every action, every heap extension (0x72b110) traced
-- with its caller's stack, and optionally a read plan read at the end with the camera's @read-ram@ over the bridge's
-- endpoint transport (the vendor read path the camera tool uses on the body). It serves the halt control (a key that
-- halts the bank, the screen and keys after it, then the read) and the heap-margin checks (a session sequence, a held
-- idle, repeated routes, single controls). Each action records its failure instead of stopping the next.
module Main (main) where

import Control.Exception (SomeException, bracket, displayException, try)
import Control.Monad (forM, forM_, replicateM)
import Data.Bits ((.&.))
import Data.Aeson (ToJSON (..), Value (..), encode, object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import qualified Data.Aeson.Key as K
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.IORef (atomicModifyIORef', modifyIORef', newIORef, readIORef, writeIORef)
import Data.List (isPrefixOf, stripPrefix)
import qualified Data.Map.Strict as Map
import Data.Maybe (isJust, listToMaybe)
import Data.Word (Word32, Word64)
import Emulation.ComposedUnit (bindComposedImage, composedPresentationSites)
import Emulation.EmulatorSlot (reexecInSlot, slotPolicyFromEnvironment)
import Emulation.PresentationSites (presentationSitesArguments)
import Emulation.ViewerRuntime (DefaultRuntime (..), Firmware (..), Workspace (..), require, resolve, stagedFirmwarePath)
import qualified Emulation.ViewerRuntime as Runtime
import Emulation.Sha256 (sha256, sha256Hex)
import Emulation.WatchObservation (Tick (..))
import EmulatorUsb
  ( Emulator, EmulatorStart (..), SiteRead (..), TraceHit (..), defaultKeyTiming, emulatedClock, emulatorCapture
  , emulatorIdleTicks, emulatorKey, emulatorPowerOff, emulatorReadMemory, emulatorTraceHitTotal, emulatorTraceHits, emulatorTraceSitesReading
  , emulatorBridgeCommand, emulatorUsbApi, startEmulator, stopEmulator )
import FujiAF.KeyPress (defaultHold, keyPressResultLine, parseKey, runKeyPress)
import FujiAF.PlanDocument (readRoutePlanFileWithBytes)
import FujiAF.ReadRam (mkRamWatch, runReadRam, singlePass)
import FujiAF.Transport (Clock (..), ensurePrivateDirectory)
import FujiModPaths (fujimodRamPushBridge)
import Numeric (readHex, showHex)
import System.Directory (canonicalizePath, doesDirectoryExist, doesFileExist)
import System.Environment (getArgs)
import System.FilePath (splitDirectories, (</>))
import System.IO (BufferMode (LineBuffering), hSetBuffering, stdout)

-- | One step: a bridge key with its stock stimulus, a press-key control over the endpoint transport, board-tick
-- seconds of idle (the break read after each second), a labelled stop (screen capture and break), a labelled
-- read of the plan with read-ram over the endpoint transport, or the bridge's power-off (the power switch, then up to
-- N instructions to the power-off end state).
data Action = BridgeKey String | PressKey String | Idle Int | Stop String | ReadRam String | PowerOff Word64 deriving (Eq, Show)

parseAction :: String -> Either String Action
parseAction text
  | Just name <- stripPrefix "press-key:" text = Right (PressKey name)
  | Just n <- stripPrefix "idle:" text, [(seconds, "")] <- reads n, seconds > 0 = Right (Idle seconds)
  | Just label <- stripPrefix "stop:" text, not (null label) = Right (Stop label)
  | Just label <- stripPrefix "read:" text, not (null label), '/' `notElem` label = Right (ReadRam label)
  | Just n <- stripPrefix "power-off:" text, [(budget, "")] <- reads n, budget > 0 = Right (PowerOff budget)
  | not (null text) && ':' `notElem` text = Right (BridgeKey text)
  | otherwise = Left ("bad action " ++ text)

data NativeRoute = InstallerComparison | RootBoundaryDiagnostic | Rtb3Diagnostic | Rtb4Diagnostic | ApplicationStartup | Task60Publications | FrozenC1

data SdBoot = SwappedImage FilePath | NativeGate NativeRoute FilePath

data Rtb4PostRead = AttachedIdle | DetachedIdle

data Options = Options
  { optNand, optReceipt, optFirmware, optRunDocument, optCard, optPlan :: Maybe FilePath
  , optSdBoot :: Maybe SdBoot
  , optComposed :: Maybe (FilePath, FilePath)
  , optActions :: [Action]
  , optTraces :: [(Word32, String)]
  , optReads :: [(Word32, Int, String)]
  , optTraceReads :: [(Word32, Int)]
  , optSdk :: Maybe FilePath
  , optRtb4PostRead :: Maybe Rtb4PostRead
  }

usage :: String
usage = unlines
  [ "xm1-halt-read-e2e --installed-nand NAND (--sd-ram-image FFBOOT | --native-sd-gate GATE | --native-root-boundary-gate GATE | --native-root-rtb3-gate GATE | --native-root-rtb4-gate GATE | --native-application-gate GATE | --native-task60-gate GATE | --native-c1-gate GATE) [--composed-elf ELF --composed-publications JSON]"
  , "    --fujimod-run-document RUN --sd-card-image CARD --receipt-output DIR [--plan PLAN] [--firmware DAT] [--fujimod-sdk SDK] ACTION..."
  , "With --fujimod-sdk the bridge is SDK/bin/fujimod-xm1-ram-push instead of the pinned build."
  , "Native gates require stop:attached and no composed image or extra actions. Installer comparison accepts 11 or the pinned 18-window plan."
  , "Root boundary, RTB3/RTB4, guarded RTB4, application startup, Task60 and C1 require their exact 11-, 61-, 71-, five-, 13- and 22-window plans."
  , "--rtb4-post-read-idle or --rtb4-post-read-detach runs one emulated second after RTB4 USB readback, respectively"
  , "still attached or with USB detached. Idle replies go in post-read-idle.json; the detach reply goes in post-read-detach.json."
  , "Boots FFBOOT's bank fresh from the committed NAND to attach, then runs each ACTION in order: KEY (the bridge's"
  , "stock stimulus), press-key:KEY (press-key's codes over the endpoint transport), idle:N (N board-tick seconds, the"
  , "heap break read after each), stop:LABEL (screen capture, heap break, the --read words and, per --trace site, its"
  , "hit count and first and last hit since the previous stop), read:LABEL (PLAN's windows read with read-ram over the"
  , "endpoint transport into DIR/read-ram-LABEL), power-off:N (POWER OFF, then up to N instructions to the stock"
  , "terminal; the bridge then admits only memory reads). Every heap extension (0x72b110: r0,"
  , "r1 = increment, lr, 512 stack bytes) is traced from attach. With PLAN (a private plan file), its windows are read"
  , "at the end with read-ram over the endpoint transport into DIR/read-ram. Inputs and the new DIR belong beneath"
  , "private-data/. Holds one emulator slot. No camera or USB I/O."
  ]

parseOptions :: [String] -> Either String Options
parseOptions = go (Options Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing [] [] [] [] Nothing Nothing)
  where
    go o@Options { optRtb4PostRead = Just _ } [] = case optSdBoot o of
      Just (NativeGate Rtb4Diagnostic _) -> Right o
      _ -> Left "RTB4 post-read observation requires --native-root-rtb4-gate"
    go o [] = Right o
    go o ("--installed-nand" : v : rest) = go o { optNand = Just v } rest
    go o ("--receipt-output" : v : rest) = go o { optReceipt = Just v } rest
    go o ("--firmware" : v : rest) = go o { optFirmware = Just v } rest
    go o@Options { optSdBoot = Nothing } ("--sd-ram-image" : v : rest) = go o { optSdBoot = Just (SwappedImage v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-sd-gate" : v : rest) = go o { optSdBoot = Just (NativeGate InstallerComparison v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-root-boundary-gate" : v : rest) = go o { optSdBoot = Just (NativeGate RootBoundaryDiagnostic v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-root-rtb3-gate" : v : rest) = go o { optSdBoot = Just (NativeGate Rtb3Diagnostic v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-root-rtb4-gate" : v : rest) = go o { optSdBoot = Just (NativeGate Rtb4Diagnostic v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-application-gate" : v : rest) = go o { optSdBoot = Just (NativeGate ApplicationStartup v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-task60-gate" : v : rest) = go o { optSdBoot = Just (NativeGate Task60Publications v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-c1-gate" : v : rest) = go o { optSdBoot = Just (NativeGate FrozenC1 v) } rest
    go o ("--fujimod-run-document" : v : rest) = go o { optRunDocument = Just v } rest
    go o ("--sd-card-image" : v : rest) = go o { optCard = Just v } rest
    go o ("--plan" : v : rest) = go o { optPlan = Just v } rest
    go o ("--fujimod-sdk" : v : rest) = go o { optSdk = Just v } rest
    go o@Options { optRtb4PostRead = Nothing } ("--rtb4-post-read-idle" : rest) =
      go o { optRtb4PostRead = Just AttachedIdle } rest
    go o@Options { optRtb4PostRead = Nothing } ("--rtb4-post-read-detach" : rest) =
      go o { optRtb4PostRead = Just DetachedIdle } rest
    go o ("--composed-elf" : elf : "--composed-publications" : publications : rest) = go o { optComposed = Just (elf, publications) } rest
    go o ("--trace" : v : rest)
      | ('0' : 'x' : digits, '=' : label) <- break (== '=') v, [(address, "")] <- readHex digits, not (null label) =
          go o { optTraces = optTraces o ++ [(address, label)] } rest
    go o ("--read" : v : rest)
      | ('0' : 'x' : digits, ':' : more) <- break (== ':') v, (count, '=' : label) <- break (== '=') more
      , [(address, "")] <- readHex digits, [(n, "")] <- reads count, n > 0, not (null label) =
          go o { optReads = optReads o ++ [(address, n, label)] } rest
    go o ("--trace-read" : v : rest)
      | ('0' : 'x' : digits, ':' : count) <- break (== ':') v, [(address, "")] <- readHex digits, [(n, "")] <- reads count, n > 0 =
          go o { optTraceReads = optTraceReads o ++ [(address, n)] } rest
    go _ (option@('-' : '-' : _) : _) = Left ("unknown option or missing value: " ++ option ++ "\n" ++ usage)
    go o (action : rest) = parseAction action >>= \a -> go o { optActions = optActions o ++ [a] } rest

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

idleQuantum :: Emulator -> IO Value
idleQuantum emulator = emulatorIdleTicks emulator (Tick (10 * ticksPerMillisecond))

settle :: Emulator -> Int -> IO ()
settle emulator ms = mapM_ (\_ -> idleQuantum emulator) [1 .. ms `div` 10]

hex :: Word32 -> String
hex value = "0x" ++ replicate (8 - length digits) '0' ++ digits
  where digits = showHex value ""

littleWord :: B.ByteString -> Word32
littleWord = B.foldr' (\byte acc -> acc * 256 + fromIntegral byte) 0

stackWords :: B.ByteString -> [String]
stackWords bytes
  | B.length bytes < 4 = []
  | otherwise = hex (littleWord (B.take 4 bytes)) : stackWords (B.drop 4 bytes)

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
  (bootArguments, bootScope) <- case optSdBoot options of
    Just (SwappedImage image) -> do
      input <- privateInput root "--sd-ram-image" (Just image)
      pure (["--sd-ram-image", input], "emulated X-M1 1.50 SD RAM image with its composed bank on the FujiMod RAM-push bridge, one boot: the actions in order with the heap break after each, heap extensions traced from attach, then read-ram over the endpoint transport")
    Just (NativeGate role gate) -> do
      require (optActions options == [Stop "attached"] && optComposed options == Nothing
        && null (optTraces options) && null (optReads options) && null (optTraceReads options))
        "native SD gate requires only stop:attached, with no composed image or additional observation requests"
      let (flag, description) = case role of
            InstallerComparison -> ("--native-sd-gate", "emulated X-M1 1.50 native SD ROM and detached application with one endpoint read")
            RootBoundaryDiagnostic -> ("--native-sd-gate", "emulated X-M1 1.50 native SD startup with one timed Root boundary read")
            Rtb3Diagnostic -> ("--native-sd-gate", "emulated X-M1 1.50 native SD startup with one bookended Root104 RTB3 receipt read")
            Rtb4Diagnostic -> ("--native-sd-gate", "emulated X-M1 1.50 native SD startup with one bookended Root104 RTB4 receipt read")
            ApplicationStartup -> ("--native-sd-gate", "emulated X-M1 1.50 native SD startup with one Root and application receipt read")
            Task60Publications -> ("--native-sd-gate", "emulated X-M1 1.50 native SD startup with one Task60 publication read")
            FrozenC1 -> ("--native-c1-gate", "emulated X-M1 1.50 frozen C1 native SD startup with one bounded endpoint read")
      input <- privateInput root flag (Just gate)
      pure ([flag, input], description)
    Nothing -> ioError (userError "an SD boot image or native gate is required")
  document <- privateInput root "--fujimod-run-document" (optRunDocument options)
  card <- privateInput root "--sd-card-image" (optCard options)
  planPath <- traverse (privateInput root "--plan" . Just) (optPlan options)
  -- Without --composed-elf the SD image boots stock alone (the stock SD RAM image) and the bridge admits no bank sites.
  presentation <- case optComposed options of
    Nothing -> pure []
    Just (elf, publications) -> do
      elfBytes <- B.readFile (resolve root elf)
      publicationsBytes <- B.readFile (resolve root publications)
      either (ioError . userError . ("composed image: " ++)) (pure . presentationSitesArguments . composedPresentationSites)
        (bindComposedImage elfBytes publicationsBytes)
  require (not (null (optActions options))) "at least one ACTION is required"
  loadedPlan <- traverse readRoutePlanFileWithBytes planPath
  let windows = maybe [] snd loadedPlan
      requirePlan count expected message = do
        (bytes, _) <- maybe (ioError (userError message)) pure loadedPlan
        require (length windows == count && sha256Hex (sha256 bytes) == expected) message
  case optSdBoot options of
    Just (NativeGate InstallerComparison _) ->
      if length windows == 11
        then pure ()
        else requirePlan 18 "97938a6d2037fe08cd1b0b9823ec21160d410fe00527b421c8217d8eb9f9122e"
          "native SD gate requires an 11-window plan or the pinned 18-window diagnostic plan"
    Just (NativeGate RootBoundaryDiagnostic _) ->
      requirePlan 11 "5cd71946d6d45a9dfa72c79e98fa868eea5c6a7de54c121ec66c8aab646da012"
        "native Root boundary gate requires the exact pinned eleven-window plan"
    Just (NativeGate Rtb3Diagnostic _) ->
      requirePlan 61 "749da0381816ee7a0908fd1276c48df6a39178d359fad5b6e92d5d362f4c4034"
        "native RTB3 gate requires the exact pinned sixty-one-window plan"
    Just (NativeGate Rtb4Diagnostic _) -> case length windows of
      61 -> requirePlan 61 "749da0381816ee7a0908fd1276c48df6a39178d359fad5b6e92d5d362f4c4034"
        "native RTB4 gate requires the exact pinned sixty-one-window plan"
      _ -> requirePlan 71 "acee3305ee12f9c2b44ece37b7e7b6ad9b16ca57ebf8e97869dcdbe5979d04f7"
        "native guarded RTB4 gate requires the exact pinned seventy-one-window plan"
    Just (NativeGate ApplicationStartup _) ->
      requirePlan 5 "97969770f7ce0a4ba0f0481479fa53f5b1614837041e2353942f3d1cbf9cb1b1"
        "native application gate requires the exact reviewed five-window plan"
    Just (NativeGate Task60Publications _) ->
      requirePlan 13 "946bdb4ecb735bc530c7cd615d577922e13e86bb788a78cc00ce3106c8d28f79"
        "native Task60 gate requires the exact thirteen-window plan"
    Just (NativeGate FrozenC1 _) ->
      requirePlan 22 "cfd8bf14b160a657c453185fa983f739ca2e29535d16724534701444081948de"
        "native C1 gate requires the exact reviewed 22-window plan"
    _ -> pure ()
  watch <- if null windows then pure Nothing else either (ioError . userError) (pure . Just) (mkRamWatch windows singlePass)
  require (not (null windows) || null [ () | ReadRam _ <- optActions options ]) "read:LABEL needs --plan"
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
        , "--fresh-boot" ]
        ++ bootArguments ++ presentation
  let bridge = maybe fujimodRamPushBridge (</> "bin/fujimod-xm1-ram-push") (optSdk options)
  bracket (startEmulator bridge destination bridgeArguments (\_ -> pure (Nothing, ()))) (\(emulator, _, _) -> stopEmulator emulator) $ \(emulator, start, ()) -> do
    putStrLn ("emulator start: " ++ show (bootStart start))
    let heapBreak = hex . littleWord <$> emulatorReadMemory emulator 0x00829a08 4
    case optSdBoot options of
      Just (SwappedImage _) ->
        emulatorTraceSitesReading emulator ((0x0072b110, "heap-extend", [StackRead 0 512])
          : [ (address, label, [ SiteRead from count | (from, count) <- optTraceReads options ]) | (address, label) <- optTraces options ])
      _ -> pure ()
    hitStart <- emulatorTraceHitTotal emulator
    cursor <- newIORef hitStart
    kept <- newIORef []
    breakAtAttach <- heapBreak
    pressCount <- newIORef (0 :: Int)
    let hitValue hit = object [ "instructions" .= traceInstructions hit, "core" .= traceCore hit, "cpsr" .= fmap hex (traceCpsr hit)
                              , "lr" .= fmap hex (traceLr hit), "sp" .= fmap hex (traceSp hit), "r0" .= hex (traceR0 hit), "r1" .= hex (traceR1 hit) ]
        -- The traced sites hit since the previous stop: count (all, per core, in handler context: IRQ or FIQ mode, or
        -- SVC on the core's ATCM handler stack below 0x70002000, where the loaders run IRQ handlers), first and last
        -- hit, first hit per core. The bridge serves hits once, so the heap extensions among them are kept for the end.
        handler hit = maybe False (\cpsr -> cpsr .&. 0x1f `elem` [0x11, 0x12]) (traceCpsr hit)
          || maybe False (\sp -> sp >= 0x70000000 && sp < 0x70002000) (traceSp hit)
        sitesSince = do
          from <- readIORef cursor
          (total, hits) <- emulatorTraceHits emulator from
          writeIORef cursor total
          modifyIORef' kept (++ [ hit | hit <- hits, traceSite hit == "heap-extend" ])
          pure (object [ K.fromString label .= object [ "count" .= length mine
                                                     , "core0" .= length [ () | hit <- mine, traceCore hit == 0 ]
                                                     , "core1" .= length [ () | hit <- mine, traceCore hit == 1 ]
                                                     , "handler" .= length (filter handler mine)
                                                     , "first" .= fmap hitValue (listToMaybe mine)
                                                     , "first_core1" .= fmap hitValue (listToMaybe [ hit | hit <- mine, traceCore hit == 1 ])
                                                     , "last" .= fmap hitValue (listToMaybe (reverse mine))
                                                     , "callers" .= callers mine ]
                       | (_, label) <- optTraces options, let mine = [ hit | hit <- hits, traceSite hit == label ] ])
        -- Hits grouped by core, return address, CPSR, r0, the --trace-read words and the 4 KiB stack page they ran on
        -- (which names the task's stack).
        callers mine = [ object ["core" .= core, "lr" .= fmap hex lr, "cpsr" .= fmap hex cpsr, "r0" .= hex r0, "reads" .= memory, "sp_page" .= fmap hex page, "count" .= n]
                       | ((core, lr, cpsr, r0, memory, page), n) <- Map.toList (Map.fromListWith (+)
                           [ ((traceCore hit, traceLr hit, traceCpsr hit, traceR0 hit, stackWords (B.concat (traceMemory hit)), (`div` 4096) <$> traceSp hit), 1 :: Int)
                           | hit <- mine ]) ]
        memoryReads = object <$> forM (optReads options) (\(address, count, label) ->
          (K.fromString label .=) . stackWords <$> emulatorReadMemory emulator address count)
        -- The plan read with read-ram over the endpoint transport into DIRECTORY.
        readPlan directory = case watch of
          Nothing -> pure Null
          Just ramWatch -> do
            ensurePrivateDirectory directory
            clock <- emulatedClock
            requests <- runReadRam ramWatch clock (emulatorUsbApi emulator) directory
            pure (object ["requests" .= requests, "windows" .= length windows])
    -- Every step records its failure, so a bridge that exits (it does after a failed control transfer) still leaves
    -- each later step's error and the result document.
    let step index action = do
          reply <- attempt $ case action of
            BridgeKey name -> attempt (emulatorKey emulator defaultKeyTiming name)
            PressKey name -> attempt (do
              key <- maybe (ioError (userError ("no press-key control " ++ name))) pure (parseKey name)
              n <- atomicModifyIORef' pressCount (\c -> (c + 1, c))
              tick <- newIORef (1000000000 :: Word64)
              let clock = TimedClock (atomicModifyIORef' tick (\t -> (t + 1000, t))) (\ms -> do
                    settle emulator (((ms + 9) `div` 10) * 10)
                    modifyIORef' tick (+ fromIntegral ms * 1000000))
                  directory = receipt </> ("press-key-" ++ show n)
              ensurePrivateDirectory directory
              toJSON . keyPressResultLine key defaultHold <$> runKeyPress key defaultHold clock (emulatorUsbApi emulator) directory)
            Idle seconds -> do
              breaks <- forM [1 .. seconds] (\_ -> settle emulator 1000 >> heapBreak)
              pure (toJSON breaks)
            Stop label -> do
              capture <- attempt (emulatorCapture emulator ("stop-" ++ show index ++ "-" ++ label))
              traced <- if null (optTraces options) then pure Null else attempt sitesSince
              memory <- attempt memoryReads
              pure (object ["capture" .= capture, "traced_since_previous_stop" .= traced, "reads" .= memory])
            PowerOff budget -> emulatorPowerOff emulator budget
            ReadRam label -> do
              result <- attempt (readPlan (receipt </> ("read-ram-" ++ label)))
              putStrLn ("read-ram " ++ label ++ ": " ++ show (encode result))
              pure result
          heap <- either (\e -> "error: " ++ displayException (e :: SomeException)) id <$> try heapBreak
          putStrLn (show index ++ " " ++ show action ++ ": break " ++ heap)
          pure (object ["index" .= index, "action" .= show action, "reply" .= reply, "break" .= heap])
    steps <- mapM (uncurry step) (zip [0 :: Int ..] (optActions options))
    from <- readIORef cursor
    (total, rest) <- either (\e -> const (from, []) (e :: SomeException)) id <$> try (emulatorTraceHits emulator from)
    writeIORef cursor total
    earlier <- readIORef kept
    let hits = earlier ++ rest
    let extensions = [ object [ "instructions" .= traceInstructions hit, "core" .= traceCore hit, "errno" .= hex (traceR0 hit)
                              , "increment" .= hex (traceR1 hit), "lr" .= fmap hex (traceLr hit), "sp" .= fmap hex (traceSp hit)
                              , "stack_words" .= stackWords (B.concat (traceMemory hit)) ]
                     | hit <- hits, traceSite hit == "heap-extend" ]
        readDirectory = receipt </> "read-ram"
    readResult <- if isJust (optRtb4PostRead options) then readPlan readDirectory else attempt (readPlan readDirectory)
    putStrLn ("read-ram: " ++ show (encode readResult))
    duringRead <- if null (optTraces options) || null windows then pure Null else attempt sitesSince
    let record = object
          [ "schema" .= (2 :: Int)
          , "scope" .= (bootScope :: String)
          , "emulator_start" .= show (bootStart start), "bridge" .= bridge
          , "run_document" .= document, "sd_card_image" .= card, "plan" .= planPath
          , "break_at_attach" .= breakAtAttach, "steps" .= steps, "heap_extensions" .= extensions, "read_ram" .= readResult
          , "traced_during_read" .= duringRead ]
    BL.writeFile (receipt </> "result.json") (encode record)
    forM_ (optRtb4PostRead options) $ \postRead -> do
      case postRead of
        AttachedIdle -> pure ()
        DetachedIdle -> do
          detached <- emulatorBridgeCommand emulator (object ["command" .= String "cable", "connected" .= False])
          connected <- either (ioError . userError) pure (parseEither (withObject "cable reply" (.: "usb_connected")) detached)
          require (not connected) "emulator did not detach USB after RTB4 readback"
          BL.writeFile (receipt </> "post-read-detach.json") (encode detached)
      idle <- replicateM 100 (idleQuantum emulator)
      BL.writeFile (receipt </> "post-read-idle.json") (encode idle)
  putStrLn ("halt-read e2e: " ++ receipt </> "result.json")

main :: IO ()
main = getArgs >>= \arguments -> if arguments == ["--help"] then putStr usage else either (ioError . userError) run (parseOptions arguments)
