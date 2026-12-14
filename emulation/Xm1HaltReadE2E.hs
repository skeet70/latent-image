{-# LANGUAGE OverloadedStrings #-}
-- | @xm1-halt-read-e2e@: one boot of an SD RAM image and its composed bank on the FujiMod RAM-push bridge, driven by a
-- list of actions, with the heap break (0x829a08) read after every action, every heap extension (0x72b110) traced
-- with its caller's stack, and optionally a read plan read at the end with the camera's @read-ram@ over the bridge's
-- endpoint transport (the vendor read path the camera tool uses on the body). It serves the halt control (a key that
-- halts the bank, the screen and keys after it, then the read) and the heap-margin checks (a session sequence, a held
-- idle, repeated routes, single controls). Each action records its failure instead of stopping the next.
module Main (main) where

import Control.Exception (SomeException, bracket, displayException, try)
import Control.Monad (forM, when)
import Data.Bits ((.&.))
import Data.Aeson (ToJSON (..), Value (..), eitherDecodeStrict', encode, object, withObject, (.:), (.=))
import Data.Aeson.Types (parseEither)
import qualified Data.Aeson.Key as K
import qualified Data.Aeson.KeyMap as KM
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import qualified Data.ByteString.Lazy as BL
import Data.IORef (atomicModifyIORef', modifyIORef', newIORef, readIORef, writeIORef)
import Data.List (isPrefixOf, stripPrefix, tails)
import qualified Data.Map.Strict as Map
import Data.Maybe (listToMaybe)
import Data.Word (Word8, Word32, Word64)
import Emulation.ComposedUnit (bindComposedImage, composedPresentationSites)
import Emulation.EmulatorSlot (reexecInSlot, slotPolicyFromEnvironment)
import Emulation.PresentationSites (presentationSitesArguments)
import Emulation.ViewerRuntime (DefaultRuntime (..), Firmware (..), Workspace (..), require, resolve, stagedFirmwarePath)
import qualified Emulation.ViewerRuntime as Runtime
import Emulation.Sha256 (Sha256, parseSha256Hex, sha256, sha256File, sha256Hex)
import Emulation.WatchObservation (Tick (..))
import EmulatorUsb
  ( BootStart (FreshBootStart), Emulator, EmulatorStart (..), SiteRead (..), TraceHit (..), defaultKeyTiming, emulatedClock, emulatorCapture
  , emulatorIdleTicks, emulatorKey, emulatorPowerOff, emulatorReadMemory, emulatorTraceHitTotal, emulatorTraceHits, emulatorTraceSitesReading
  , emulatorUsbApi, startEmulator, stopEmulator )
import FujiAF.JSON (decodeStrict)
import FujiAF.KeyPress (defaultHold, keyPressResultLine, parseKey, runKeyPress)
import FujiAF.PlanDocument (parseRoutePlan, privateRegular, readRoutePlanFile)
import FujiAF.ReadRam (mkRamWatch, ramCaptureName, runReadRam, singlePass)
import FujiAF.ReadRamArchive (archiveBinding, archivePayloads, ramPayloads, readPinnedRamWatch, verifyArchive)
import FujiAF.Routes (RouteWindow (..))
import FujiAF.Transport (Clock (..), ensurePrivateDirectory)
import FujiModPaths (fujimodRamPushBridge)
import Numeric (readHex, showHex)
import System.Directory (canonicalizePath, doesDirectoryExist, doesFileExist)
import System.Environment (getArgs)
import System.Exit (ExitCode (ExitSuccess), exitSuccess)
import System.FilePath (splitDirectories, (</>))
import System.IO (BufferMode (LineBuffering), Handle, IOMode (ReadMode), hClose, hSetBuffering, stdout, withBinaryFile)
import System.Process (CreateProcess (std_in, std_out), StdStream (CreatePipe), proc, waitForProcess, withCreateProcess)
import Text.Read (readMaybe)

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

data NativeRoute = InstallerComparison | FrozenC1 | WriterFreeTask1 | FixedProbe | StartupDispatch | StartupDispatchNoCharge
  | StartupDispatchNeverDonePositive | StartupDispatchNeverDoneGuarded

data SdBoot = SwappedImage FilePath | NativeGate NativeRoute FilePath

data Options = Options
  { optNand, optReceipt, optFirmware, optRunDocument, optCard, optPlan :: Maybe FilePath
  , optSdBoot :: Maybe SdBoot
  , optComposed :: Maybe (FilePath, FilePath)
  , optActions :: [Action]
  , optTraces :: [(Word32, String)]
  , optReads :: [(Word32, Int, String)]
  , optTraceReads :: [(Word32, Int)]
  , optSdk :: Maybe FilePath
  , optDispatchPreflight :: Bool
  }

usage :: String
usage = unlines
  [ "xm1-halt-read-e2e --installed-nand NAND (--sd-ram-image FFBOOT | --native-sd-gate GATE | --native-c1-gate GATE | --native-task1-gate GATE | --native-fixed-probe-gate GATE | --native-startup-dispatch-gate GATE | --native-startup-dispatch-no-charge-gate GATE) [--composed-elf ELF --composed-publications JSON]"
  , "    --fujimod-run-document RUN --sd-card-image CARD --receipt-output DIR [--plan PLAN] [--firmware DAT] [--fujimod-sdk SDK] ACTION..."
  , "With --fujimod-sdk the bridge is SDK/bin/fujimod-xm1-ram-push instead of the pinned build."
  , "Native gates require stop:attached and no composed image or extra actions. C1 requires its exact 22-window plan; the installer comparison needs 11 windows."
  , "The writer-free task-1 gate requires exactly one 128-byte window at 0x00aca400."
  , "The fixed probe requires the exact 144-byte read plan and stop:attached; it sends only that stock read exchange."
  , "The startup dispatcher requires its exact six high-view windows. --startup-dispatch-preflight checks the gate and plan without starting the guest."
  , "The never-done diagnostic gates select the exact high-input document. The positive gate refuses before USB attachment."
  , "xm1-halt-read-e2e --check-startup-dispatch-receipt ARCHIVE checks retained reply files, journals and both snapshots without starting a guest."
  , "xm1-halt-read-e2e --decode-startup-dispatch-capture READ_RAM_DIRECTORY FFBOOT validates a camera archive and decodes its captured bytes offline."
  , "xm1-halt-read-e2e --decode-startup-dispatch-no-charge-capture PINNED_PLAN READ_RAM_DIRECTORY FFBOOT verifies a complete native role-2 archive and decodes it offline."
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
parseOptions = go (Options Nothing Nothing Nothing Nothing Nothing Nothing Nothing Nothing [] [] [] [] Nothing False)
  where
    go o [] = Right o
    go o ("--installed-nand" : v : rest) = go o { optNand = Just v } rest
    go o ("--receipt-output" : v : rest) = go o { optReceipt = Just v } rest
    go o ("--firmware" : v : rest) = go o { optFirmware = Just v } rest
    go o@Options { optSdBoot = Nothing } ("--sd-ram-image" : v : rest) = go o { optSdBoot = Just (SwappedImage v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-sd-gate" : v : rest) = go o { optSdBoot = Just (NativeGate InstallerComparison v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-c1-gate" : v : rest) = go o { optSdBoot = Just (NativeGate FrozenC1 v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-task1-gate" : v : rest) = go o { optSdBoot = Just (NativeGate WriterFreeTask1 v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-fixed-probe-gate" : v : rest) = go o { optSdBoot = Just (NativeGate FixedProbe v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-startup-dispatch-gate" : v : rest) = go o { optSdBoot = Just (NativeGate StartupDispatch v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-startup-dispatch-no-charge-gate" : v : rest) = go o { optSdBoot = Just (NativeGate StartupDispatchNoCharge v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-startup-dispatch-never-done-positive-gate" : v : rest) = go o { optSdBoot = Just (NativeGate StartupDispatchNeverDonePositive v) } rest
    go o@Options { optSdBoot = Nothing } ("--native-startup-dispatch-never-done-guarded-gate" : v : rest) = go o { optSdBoot = Just (NativeGate StartupDispatchNeverDoneGuarded v) } rest
    go o@Options { optDispatchPreflight = False } ("--startup-dispatch-preflight" : rest) = go o { optDispatchPreflight = True } rest
    go o ("--fujimod-run-document" : v : rest) = go o { optRunDocument = Just v } rest
    go o ("--sd-card-image" : v : rest) = go o { optCard = Just v } rest
    go o ("--plan" : v : rest) = go o { optPlan = Just v } rest
    go o ("--fujimod-sdk" : v : rest) = go o { optSdk = Just v } rest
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

settle :: Emulator -> Int -> IO ()
settle emulator ms = mapM_ (\_ -> emulatorIdleTicks emulator (Tick (10 * ticksPerMillisecond))) [1 .. ms `div` 10]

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

fixedProbeDigests :: FilePath -> IO (Sha256, Sha256)
fixedProbeDigests receipt = do
  let cap = 16 * 1024 * 1024
  bytes <- withBinaryFile (receipt </> "bridge" </> "native-application.json") ReadMode (`B.hGet` (cap + 1))
  require (B.length bytes <= cap) "native fixed-probe receipt exceeds its bound"
  either (ioError . userError) pure (eitherDecodeStrict' bytes >>= parseEither parse)
  where
    parse = withObject "native application receipt" $ \record -> record .: "fixed_probe" >>= withObject "fixed probe evidence" (\proof -> do
      detached <- proof .: "detached_sha256" >>= either fail pure . parseSha256Hex
      final <- proof .: "final_sha256" >>= either fail pure . parseSha256Hex
      pure (detached, final))

dispatchWindows :: [(Int, Int)]
dispatchWindows = [(0x40aca920,32),(0x40aca940,224),(0x40acaa20,224),(0x40acab00,160),(0x40acaba0,224),(0x40acac80,64)]

dispatchBytes :: Int
dispatchBytes = sum (map snd dispatchWindows)

fromHexBytes :: String -> Maybe B.ByteString
fromHexBytes = fmap B.pack . go
  where
    go [] = Just []
    go (a:b:rest) | lowerHex a && lowerHex b = case readHex [a,b] of
      [(byte, "")] -> (byte :) <$> go rest
      _ -> Nothing
    go _ = Nothing
    lowerHex c = ('0' <= c && c <= '9') || ('a' <= c && c <= 'f')

wordBytes :: Word32 -> [Word8]
wordBytes value = [ fromIntegral (value `div` (256 ^ shift)) | shift <- [(0 :: Int)..3] ]

requestBytes :: Word32 -> [Word32] -> B.ByteString
requestBytes op rest = B.pack (concatMap wordBytes (op : 0 : 0 : 0 : rest))

dispatchWireEvidence :: FilePath -> [B.ByteString] -> IO Int
dispatchWireEvidence directory payloads = do
  journal <- events "journal.v1" (256 * 1024)
  outgoing <- events "outgoing.v1" (32 * 1024)
  replies <- traverse (maybe (ioError (userError "malformed SD dispatcher transport reply")) pure . parseReply)
    [body | ("reply-before-deadline-check", body) <- journal]
  sent <- traverse (maybe (ioError (userError "malformed SD dispatcher outgoing transfer")) pure . outgoingBytes) outgoing
  let (sizes, bodies) = unzip replies
      wantedSizes = [12,8,12,32,12,128,12,36,12,292]
        ++ concatMap (\(_, n) -> [12,36,12,n+36]) dispatchWindows ++ [12,2]
      wantedPayloadSizes = [0,8,0,0,0,128,0,0,0,292]
        ++ concatMap (\(_, n) -> [0,0,0,n+36]) dispatchWindows ++ [0,2]
  require (sizes == wantedSizes && map B.length bodies == wantedPayloadSizes && length payloads == 6)
    "SD dispatcher transfer count, sizes, or window count differs"
  let open = bodies !! 1
      identity = bodies !! 5
      config = bodies !! 9
      sid = [B.index open 1, B.index open 0]
      control :: Word8 -> Int -> [Word8] -> B.ByteString
      control op bytes session = B.pack ([op,0,0,0,0,0,0,0,fromIntegral (bytes `div` 256),fromIntegral bytes] ++ session)
      fixed = [control 0xc0 8 [0,0],control 0xd0 32 sid,requestBytes 0x150000 [4,0,0,0],control 0xd1 128 sid
        ,control 0xd0 36 sid,requestBytes 0x1a0002 [2,1,0,0,256],control 0xd1 292 sid]
      header addr n = requestBytes 0x200001 [2,0,0,fromIntegral addr,fromIntegral n]
      request (addr,n) = [control 0xd0 36 sid,header addr n,control 0xd1 (n+36) sid]
      dispatchControl bytes = "dispatch ControlWrite 67 0 0 0 " ++ show (B.unpack bytes)
      dispatchOut bytes = "dispatch BulkOut 2 " ++ show (B.unpack bytes)
      dispatchIn n = "dispatch BulkIn 129 " ++ show (n :: Int)
      windowDispatch (addr,n) = [dispatchControl (control 0xd0 36 sid),dispatchOut (header addr n)
        ,dispatchControl (control 0xd1 (n+36) sid),dispatchIn (n+36)]
      expectedDispatch =
        [dispatchControl (control 0xc0 8 [0,0]),dispatchIn 8
        ,dispatchControl (control 0xd0 32 sid),dispatchOut (requestBytes 0x150000 [4,0,0,0])
        ,dispatchControl (control 0xd1 128 sid),dispatchIn 128
        ,dispatchControl (control 0xd0 36 sid),dispatchOut (requestBytes 0x1a0002 [2,1,0,0,256])
        ,dispatchControl (control 0xd1 292 sid),dispatchIn 292]
        ++ concatMap windowDispatch dispatchWindows ++ [dispatchControl (control 0xc4 2 sid),dispatchIn 2]
  require (B.drop 2 open == B.pack [0,0,0,0,1,0]
    && B.take 26 identity == B.pack ([0,0,21,0] ++ replicate 12 0 ++ [88,0,45,0,77,0,49,0,0,0])
    && B.take 36 config == requestBytes 0x1a0002 [2,1,0,0,256] && B.index config (36+0xf7) /= 0
    && sent == fixed ++ concatMap request dispatchWindows ++ [control 0xc4 2 sid])
    "SD dispatcher raw open, identity, f7, request sequence or close differs"
  require ([body | ("stage-intent",body) <- journal, "dispatch " `isPrefixOf` body] == expectedDispatch)
    "SD dispatcher raw journal endpoint or operation differs"
  let ramReplies = [bodies !! i | i <- [13,17..33]]
      captures = zipWith3 (\(addr,n) payload raw -> B.length payload == n && raw == header addr n <> payload)
        dispatchWindows payloads ramReplies
      exact event body = [v | (k,v) <- journal, k == event] == [body]
      expectedRows = zipWith3 (\i (addr,n) payload -> "pass=0;index=" ++ show i ++ ";address=" ++ hex (fromIntegral addr)
        ++ ";length=" ++ show n ++ ";purpose=" ++ purposes !! i ++ ";sha256=" ++ sha256Hex (sha256 payload))
        [0..5] dispatchWindows payloads
      purposes = ["startup dispatcher identity","startup dispatcher lane A header and events 1-6"
        ,"startup dispatcher lane A events 7-13","startup dispatcher lane A events 14-18"
        ,"startup dispatcher lane B header and events 1-6","startup dispatcher lane B events 7-8"]
  require (and captures && exact "prepared" "read-ram;windows=6;passes=1;interval-ms=0;read-requests=6;writes=none"
    && case [v | ("pass-start",v) <- journal] of [v] -> "pass=0;" `isPrefixOf` v; _ -> False)
    "SD dispatcher captured payload or one-pass journal differs"
  require ([v | ("ram-read",v) <- journal] == expectedRows
    && exact "read-ram-complete-stock-unverified" "6 read requests;passes=1;no write sent"
    && all ((/= "session-uncertain") . fst) journal)
    "SD dispatcher raw journal did not complete six ordered read-only windows"
  pure (length replies)
  where
    events name cap = do
      bytes <- privateRegular "SD dispatcher journal" (directory </> name) cap
      traverse (maybe (ioError (userError "malformed SD dispatcher journal event")) pure . parseEvent . BC.unpack) (BC.lines bytes)
    parseEvent line = case readMaybe line :: Maybe (Int,String,String,String,String) of
      Just (1,"camera",_,name,body) -> Just (name,body)
      _ -> Nothing
    parseReply body = do
      (size, payload) <- readMaybe body :: Maybe (Int, String)
      bytes <- fromHexBytes payload
      if B.null bytes || B.length bytes == size then Just (size, bytes) else Nothing
    outgoingBytes ("outgoing-before-dispatch", body) =
      listToMaybe [suffix | rest <- tails body, Just suffix <- [stripPrefix ";bytes=" rest]] >>= fromHexBytes
    outgoingBytes _ = Nothing

dispatchPausedBytes :: FilePath -> IO (B.ByteString, B.ByteString)
dispatchPausedBytes receipt = do
  bytes <- privateRegular "native startup-dispatch receipt" receipt (16 * 1024 * 1024)
  either (ioError . userError) pure (decodeStrict bytes >>= parseEither parse)
  where
    parse = withObject "native application receipt" $ \record ->
      record .: "startup_dispatch" >>= withObject "startup dispatcher evidence" (\proof -> do
        let final key = proof .: key >>= withObject (K.toString key ++ " result") (\result ->
              case KM.keys result of
                ["Ok"] -> result .: "Ok"
                _ -> fail ("startup-dispatch " ++ K.toString key ++ " requires exactly one Ok arm"))
            snapshot label encoded digestText = do
              wire <- maybe (fail ("invalid startup-dispatch " ++ label ++ " snapshot bytes")) pure (fromHexBytes encoded)
              digest <- either fail pure (parseSha256Hex digestText)
              if B.length wire == dispatchBytes && sha256 wire == digest
                then pure wire
                else fail ("startup-dispatch " ++ label ++ " snapshot length or digest differs")
        detachedHex <- proof .: "detached_hex"
        detachedDigest <- proof .: "detached_sha256"
        finalHex <- final "final_hex"
        finalDigest <- final "final_sha256"
        detached <- snapshot "detached" detachedHex detachedDigest
        finished <- snapshot "final" finalHex finalDigest
        pure (detached, finished))

readDispatchExchange :: FilePath -> FilePath -> IO ([B.ByteString], Int)
readDispatchExchange exchange replies = do
  payloads <- forM dispatchWindows $ \(address, cap) ->
    privateRegular "startup-dispatch reply" (replies </> (ramCaptureName 0 address ++ ".bin")) cap
  transfers <- dispatchWireEvidence exchange payloads
  pure (payloads, transfers)

dispatchReadback :: FilePath -> FilePath -> FilePath -> IO Value
dispatchReadback application exchange replies = do
  (payloads, transfers) <- readDispatchExchange exchange replies
  let wire = B.concat payloads
  (detached, final) <- dispatchPausedBytes application
  require (B.length wire == dispatchBytes && wire == detached && wire == final)
    "native startup-dispatch replies differ from the exact paused and final bytes"
  pure (object ["requests" .= length payloads, "transfers" .= transfers, "windows" .= dispatchWindows
    , "bytes" .= B.length wire, "sha256" .= sha256Hex (sha256 wire)
    , "window_sha256" .= map (sha256Hex . sha256) payloads])

privateDispatchDirectory :: Workspace -> FilePath -> IO FilePath
privateDispatchDirectory root supplied = do
  private <- canonicalizePath (resolve root "private-data")
  directory <- canonicalizePath (resolve root supplied)
  exists <- doesDirectoryExist directory
  require (exists && splitDirectories private `isPrefixOf` splitDirectories directory)
    "startup-dispatch receipt archive must be a directory beneath private-data/"
  pure directory

checkArchivedDispatch :: FilePath -> IO ()
checkArchivedDispatch supplied = do
  root <- Runtime.workspace Nothing
  directory <- privateDispatchDirectory root supplied
  evidence <- dispatchReadback (directory </> "native-application.json") directory directory
  BL.putStr (encode (object ["schema" .= (1 :: Int), "scope" .= ("archived startup-dispatch readback" :: String), "read_ram" .= evidence]) <> "\n")

decodeDispatchCapture :: FilePath -> FilePath -> IO ()
decodeDispatchCapture supplied artifact = do
  root <- Runtime.workspace Nothing
  directory <- privateDispatchDirectory root supplied
  ffboot <- privateInput root "startup-dispatch FFBOOT" (Just artifact)
  (payloads, _) <- readDispatchExchange directory (directory </> "ram")
  let command = (proc fujimodRamPushBridge ["--decode-startup-dispatch-wire", ffboot]) { std_in = CreatePipe }
  withCreateProcess command $ \input _ _ handle -> do
    sendDispatchWire input payloads
    code <- waitForProcess handle
    require (code == ExitSuccess) "startup-dispatch archive did not contain a complete loss-free mode-1 record"

decodeNoChargeDispatchCapture :: FilePath -> FilePath -> FilePath -> IO ()
decodeNoChargeDispatchCapture suppliedPlan suppliedArchive artifact = do
  root <- Runtime.workspace Nothing
  directory <- privateDispatchDirectory root suppliedArchive
  ffboot <- privateInput root "startup-dispatch no-charge FFBOOT" (Just artifact)
  plan <- privateInput root "startup-dispatch no-charge read plan" (Just suppliedPlan)
  watch <- readPinnedRamWatch "bceef875d424cc4e2d39463c7b51cc43e0f381e42120136700b770c6d88e1deb" plan
  archive <- verifyArchive watch directory
  let wire = B.concat (ramPayloads (archivePayloads archive))
      command = (proc fujimodRamPushBridge ["--decode-startup-dispatch-no-charge-wire", ffboot])
        { std_in = CreatePipe, std_out = CreatePipe }
      decoderOutputCap = 32 * 1024
  withCreateProcess command $ \input output _ handle -> do
    sendDispatchWire input [wire]
    source <- maybe (ioError (userError "missing startup-dispatch decoder output pipe")) pure output
    raw <- B.hGet source (decoderOutputCap + 1)
    require (B.length raw <= decoderOutputCap) "startup-dispatch decoder output exceeds its bound"
    result <- if B.null raw then pure Nothing else Just <$> either fail pure (eitherDecodeStrict' raw :: Either String Value)
    code <- waitForProcess handle
    let complete = code == ExitSuccess
    require (not complete || result /= Nothing) "successful startup-dispatch decoder lacked a report"
    BL.putStr (encode (object
      [ "schema" .= (1 :: Int), "archive" .= archiveBinding archive
      , "wire_sha256" .= sha256Hex (sha256 wire)
      , "complete" .= complete, "decoder" .= result
      ]) <> "\n")
    require complete "startup-dispatch archive did not contain a complete loss-free mode-1 record"

sendDispatchWire :: Maybe Handle -> [B.ByteString] -> IO ()
sendDispatchWire input payloads = do
  sink <- maybe (ioError (userError "missing startup-dispatch decoder input pipe")) pure input
  mapM_ (B.hPut sink) payloads
  hClose sink

run :: Options -> IO ()
run options = do
  hSetBuffering stdout LineBuffering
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
            FrozenC1 -> ("--native-c1-gate", "emulated X-M1 1.50 frozen C1 native SD startup with one bounded endpoint read")
            WriterFreeTask1 -> ("--native-task1-gate", "emulated X-M1 1.50 writer-free task-1 SD control with one report window")
            FixedProbe -> ("--native-fixed-probe-gate", "emulated X-M1 1.50 frozen current-layout fixed probe with one stock vendor read")
            StartupDispatch -> ("--native-startup-dispatch-gate", "emulated X-M1 1.50 startup dispatcher with one stock vendor session and six high-view reads")
            StartupDispatchNoCharge -> ("--native-startup-dispatch-no-charge-gate", "emulated X-M1 1.50 startup dispatcher with bounded charger observation and six high-view reads")
            StartupDispatchNeverDonePositive -> ("--native-startup-dispatch-never-done-positive-gate", "emulated X-M1 1.50 unguarded high-input charger veto before USB")
            StartupDispatchNeverDoneGuarded -> ("--native-startup-dispatch-never-done-guarded-gate", "emulated X-M1 1.50 no-charge high-input diagnostic and six high-view reads")
      input <- privateInput root flag (Just gate)
      case role of
        FixedProbe -> do
          bytes <- privateRegular "native fixed-probe gate" input 65536
          require (sha256Hex (sha256 bytes) == "7a65b101743c8026a9d07db10d398cc251af4913524692cd0fe4f312b2d783d8")
            "native fixed-probe gate bytes differ"
        StartupDispatch -> do
          bytes <- privateRegular "native startup-dispatch gate" input 65536
          require (sha256Hex (sha256 bytes) == "c37f134762999c58c0612e4311c8f648dde3d007c1361b0206fd4c78ebd1ead0")
            "native startup-dispatch gate bytes differ"
        StartupDispatchNoCharge -> do
          bytes <- privateRegular "native startup-dispatch no-charge gate" input 65536
          require (sha256Hex (sha256 bytes) == "885d3f760e097a7076b70e10107a607fe035f4f5b8f24cf191193f6d51a60caf")
            "native startup-dispatch no-charge gate bytes differ"
        StartupDispatchNeverDonePositive -> do
          digest <- sha256Hex . sha256 <$> privateRegular "never-done unguarded gate" input 65536
          require (digest == "3dae42131a62590dad46c8a06700b21e8551e291a8e3b3297c6c90a05ae73d78") "never-done positive gate bytes differ"
        StartupDispatchNeverDoneGuarded -> do
          digest <- sha256Hex . sha256 <$> privateRegular "never-done guarded gate" input 65536
          require (digest == "916d9ed501e4f39449b5e8906f366c87d4d7aef64539e33108b49eed3fee0156") "never-done guarded gate bytes differ"
        _ -> pure ()
      pure ([flag, input], description)
    Nothing -> ioError (userError "--sd-ram-image or one native SD gate is required")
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
  let fixedProbe = case optSdBoot options of Just (NativeGate FixedProbe _) -> True; _ -> False
      startupDispatch = case optSdBoot options of
        Just (NativeGate StartupDispatch _) -> True
        Just (NativeGate StartupDispatchNoCharge _) -> True
        Just (NativeGate StartupDispatchNeverDonePositive _) -> True
        Just (NativeGate StartupDispatchNeverDoneGuarded _) -> True
        _ -> False
      neverDone = case optSdBoot options of
        Just (NativeGate StartupDispatchNeverDonePositive _) -> True
        Just (NativeGate StartupDispatchNeverDoneGuarded _) -> True
        _ -> False
  when startupDispatch $ do
    digest <- sha256Hex . sha256 <$> privateRegular "startup-dispatch run document" document 1048576
    let expected = if neverDone
          then "cc12a8623f30056a97892f6b7bee67ccbd8d64dbeacab422e093256634c514d5"
          else "08ca51489a7e634baca898f66f3ff8762e3c67ce8b2ba74b0d3756741924e7d7"
    require (digest == expected) "startup-dispatch run document bytes differ"
  require (not (optDispatchPreflight options) || startupDispatch) "startup-dispatch preflight requires its native gate"
  windows <- if fixedProbe
    then do
      path <- maybe (ioError (userError "native fixed probe needs its exact 144-byte plan")) pure planPath
      bytes <- privateRegular "native fixed-probe plan" path 4096
      require (sha256Hex (sha256 bytes) == "f797a00e65588f5d32e5decf1160a738b6a33b0ba550fb53518e974c5ff94367")
        "native fixed probe needs its exact 144-byte plan at 0x00aca400"
      either (ioError . userError) parseRoutePlan (eitherDecodeStrict' bytes)
    else maybe (pure []) readRoutePlanFile planPath
  case optSdBoot options of
    Just (NativeGate InstallerComparison _) -> require (length windows == 11) "native SD gate requires one 11-window plan"
    Just (NativeGate FrozenC1 _) -> do
      path <- maybe (ioError (userError "native C1 gate requires the reviewed startup-only plan")) pure planPath
      digest <- sha256Hex <$> sha256File path
      require (length windows == 22 && digest == "cfd8bf14b160a657c453185fa983f739ca2e29535d16724534701444081948de")
        "native C1 gate requires the exact reviewed 22-window plan"
    Just (NativeGate WriterFreeTask1 _) ->
      require (case windows of [RouteWindow 0 0x00aca400 128 _] -> True; _ -> False)
        "native task-1 gate requires one 128-byte window at 0x00aca400"
    _ -> pure ()
  when startupDispatch $ do
    path <- maybe (ioError (userError "native startup-dispatch needs its exact six-window plan")) pure planPath
    bytes <- privateRegular "native startup-dispatch plan" path 4096
    require (sha256Hex (sha256 bytes) == "bceef875d424cc4e2d39463c7b51cc43e0f381e42120136700b770c6d88e1deb"
      && map (\window -> (routeWindowAddress window, routeWindowBytes window)) windows == dispatchWindows)
      "native startup-dispatch needs its exact six-window high-view plan"
  watch <- if null windows then pure Nothing else either (ioError . userError) (pure . Just) (mkRamWatch windows singlePass)
  require (not (null windows) || null [ () | ReadRam _ <- optActions options ]) "read:LABEL needs --plan"
  receipt <- maybe (ioError (userError "--receipt-output is required")) (pure . resolve root) (optReceipt options)
  existing <- doesDirectoryExist receipt
  require (not existing) "--receipt-output must be a new directory"
  when (optDispatchPreflight options) $ do
    putStrLn "native startup-dispatch plan and gate admitted without opening the guest"
    exitSuccess
  arguments <- getArgs
  policy <- slotPolicyFromEnvironment
  reexecInSlot policy arguments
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
  let startBridge = startEmulator bridge destination bridgeArguments (\_ -> pure (Nothing, ()))
      stopBridge (emulator, _, _) = stopEmulator emulator
      runFixedProbe = do
        ramWatch <- maybe (ioError (userError "native fixed probe lacks its read plan")) pure watch
        let directory = receipt </> "read-ram"
        startKind <- bracket startBridge stopBridge $ \(emulator, start, ()) -> do
          require (bootStart start == FreshBootStart) "native fixed probe did not start from reset"
          ensurePrivateDirectory directory
          clock <- emulatedClock
          requests <- runReadRam ramWatch clock (emulatorUsbApi emulator) directory
          require (requests == 1) "native fixed probe requires exactly one vendor RAM reply"
          pure (bootStart start)
        block <- privateRegular "fixed-probe reply" (directory </> "ram" </> "000-00aca400.bin") 144
        (detached, final) <- fixedProbeDigests receipt
        let digest = sha256 block
        require (B.length block == 144 && digest == detached && digest == final)
          "native fixed-probe vendor reply does not equal both paused observations"
        BL.writeFile (receipt </> "result.json") (encode (object
          [ "schema" .= (2 :: Int), "scope" .= (bootScope :: String), "emulator_start" .= show startKind
          , "bridge" .= bridge, "run_document" .= document, "sd_card_image" .= card, "plan" .= planPath
          , "read_ram" .= object ["requests" .= (1 :: Int), "windows" .= (1 :: Int), "sha256" .= sha256Hex digest] ]))
      runDispatch = do
        ramWatch <- maybe (ioError (userError "native startup-dispatch lacks its read plan")) pure watch
        let directory = receipt </> "read-ram"
        startKind <- bracket startBridge stopBridge $ \(emulator, start, ()) -> do
          require (bootStart start == FreshBootStart) "native startup-dispatch did not start from reset"
          ensurePrivateDirectory directory
          clock <- emulatedClock
          requests <- runReadRam ramWatch clock (emulatorUsbApi emulator) directory
          require (requests == 6) "native startup-dispatch requires exactly six vendor RAM replies"
          pure (bootStart start)
        evidence <- dispatchReadback (receipt </> "bridge" </> "native-application.json") directory (directory </> "ram")
        BL.writeFile (receipt </> "result.json") (encode (object
          [ "schema" .= (2 :: Int), "scope" .= (bootScope :: String), "emulator_start" .= show startKind
          , "bridge" .= bridge, "run_document" .= document, "sd_card_image" .= card, "plan" .= planPath
          , "read_ram" .= evidence ]))
  if fixedProbe then runFixedProbe else if startupDispatch then runDispatch else bracket startBridge stopBridge $ \(emulator, start, ()) -> do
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
          Just ramWatch -> attempt (do
            ensurePrivateDirectory directory
            clock <- emulatedClock
            requests <- runReadRam ramWatch clock (emulatorUsbApi emulator) directory
            pure (object ["requests" .= requests, "windows" .= length windows]))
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
              result <- readPlan (receipt </> ("read-ram-" ++ label))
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
    readResult <- readPlan readDirectory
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
  putStrLn ("halt-read e2e: " ++ receipt </> "result.json")

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  ["--help"] -> putStr usage
  ["--check-startup-dispatch-receipt", directory] -> checkArchivedDispatch directory
  ["--decode-startup-dispatch-capture", directory, artifact] -> decodeDispatchCapture directory artifact
  ["--decode-startup-dispatch-no-charge-capture", plan, directory, artifact] -> decodeNoChargeDispatchCapture plan directory artifact
  _ -> either (ioError . userError) run (parseOptions arguments)
