{-# LANGUAGE OverloadedStrings #-}
-- | press-key: one stock X-M1 1.50 button press and its release, each
-- published through the key scanner's post-debounce entry key_release_event
-- (0x006a1c50) by a request-buffer bootstrap on the ff80 query callback.
-- reports/key-press-injection.md records the evidence and the review request.
module FujiAF.KeyPress
  ( Key(..), keys, keyName, parseKey
  , InputCode(..), pressCode, releaseCode
  , HoldMs, holdMilliseconds, mkHold, defaultHold
  , keyEventEntry, keyEventBootstrapBytes
  , keyNotificationSink, keyNotificationDispatcher, deviceNotificationCallback, deviceNotificationRouter
  , KeyPressOutcome(..), runKeyPress, keyPressArguments, keyPressJournalCapBytes, keyPressResultLine
  ) where

import Control.Exception (SomeException, displayException, mask, try)
import Control.Monad (unless)
import Data.Aeson (Value, object, (.=))
import Data.Bits ((.&.), (.|.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.IORef
import Data.Word (Word8, Word32)
import Numeric (showHex)
import System.FilePath ((</>))
import FujiAF.JSON (encodeCanonical)
import FujiAF.RamPush
import FujiAF.Transport
import qualified FujiAF.Broker as P

-- | The controls this operation presses. MENU and OK are one button on the
-- X-M1, as are DISP and BACK; the half-press is shutter stage S1.
data Key = KeyMenuOk | KeyUp | KeyDown | KeyLeft | KeyRight | KeyDispBack | KeyHalfPress
  deriving (Eq, Show, Enum, Bounded)

keys :: [Key]
keys = [minBound .. maxBound]

keyName :: Key -> String
keyName key = case key of
  KeyMenuOk -> "menu-ok"
  KeyUp -> "up"
  KeyDown -> "down"
  KeyLeft -> "left"
  KeyRight -> "right"
  KeyDispBack -> "disp-back"
  KeyHalfPress -> "half-press"

parseKey :: String -> Maybe Key
parseKey name = lookup name [(keyName key, key) | key <- keys]

-- | A scanner input code as key_release_event takes it.
newtype InputCode = InputCode { inputCodeWord :: Word32 } deriving (Eq, Show)

-- | Codes from the image-4 named-key table at 0x007a018c, bound to the
-- physical controls in reports/input-map-150.md section 4 (E-PRESS-MAP-150).
pressCode :: Key -> InputCode
pressCode key = InputCode $ case key of
  KeyMenuOk -> 0x01
  KeyUp -> 0x02
  KeyDown -> 0x03
  KeyLeft -> 0x04
  KeyRight -> 0x05
  KeyHalfPress -> 0x07
  KeyDispBack -> 0x09

-- | The scanner publishes a release as the press code plus 0x80.
releaseCode :: Key -> InputCode
releaseCode key = InputCode (inputCodeWord (pressCode key) .|. 0x80)

-- | Host time between the press and the release publication.
newtype HoldMs = HoldMs Int deriving (Eq, Show)

holdMilliseconds :: HoldMs -> Int
holdMilliseconds (HoldMs ms) = ms

mkHold :: Int -> Either String HoldMs
mkHold ms
  | ms >= 50 && ms <= 10000 = Right (HoldMs ms)
  | otherwise = Left "--hold-ms must be 50..10000"

defaultHold :: HoldMs
defaultHold = HoldMs 100

-- | key_release_event: for every pressCode and releaseCode it calls
-- key_release_notification(code, 0) and returns that call's status.
keyEventEntry :: Address
keyEventEntry = Address 0x006a1c50

-- | The cell key_release_notification calls through; battery_create_wrapper
-- (0x006a282c) stores dispatch_device_notification there when syscont startup
-- completes, replacing the boot-time queue callback 0x0073ad44.
keyNotificationSink :: Address
keyNotificationSink = Address 0x0095b074

keyNotificationDispatcher :: Word32
keyNotificationDispatcher = 0x0072b680

-- | The cell dispatch_device_notification calls through, set to
-- device_notification_router by register_device_notification_callback (0x0072b6ec).
deviceNotificationCallback :: Address
deviceNotificationCallback = Address 0x00829a0c

deviceNotificationRouter :: Word32
deviceNotificationRouter = 0x0072b210

-- | The allocator bootstrap with its BLEQ retargeted: on CPU0 it calls
-- key_release_event(tag) and stores {status, CP14 identity} at the output
-- descriptor r1 names; elsewhere it stores {tag, identity} without the call.
keyEventBootstrapBytes :: B.ByteString
keyEventBootstrapBytes = B.pack (concatMap word32le
  [ 0xe92d4032  -- push {r1, r4, r5, lr}
  , 0xe1a05001  -- mov r5, r1
  , 0xee124e10  -- mrc p14, 0, r4, c2, c0, 0
  , 0xe3140a01  -- tst r4, #0x1000
  , 0x0b000000 .|. (((unAddress keyEventEntry - 0x01469b30 - 8) `shiftR` 2) .&. 0x00ffffff)  -- bleq key_release_event
  , 0xe8850011  -- stmia r5, {r0, r4}
  , 0xe3a00002  -- mov r0, #2
  , 0xe8bd8032  -- pop {r1, r4, r5, pc}
  ])

word32le :: Word32 -> [Word8]
word32le value = [fromIntegral (value `shiftR` shift) | shift <- [0,8,16,24]]

wordOf :: B.ByteString -> Word32
wordOf bytes = sum [fromIntegral byte * 256^index | (index,byte) <- zip [0..3::Int] (B.unpack (B.take 4 bytes))]

hex32 :: Word32 -> String
hex32 value = "0x" ++ replicate (8 - length digits) '0' ++ digits where digits = showHex value ""

cpu0Identity :: Word32
cpu0Identity = 0x4003

data KeyPressOutcome
  = KeyPressed
  | KeyPressRefused String
  | KeyPressUncertain String
  deriving (Eq, Show)

-- | KEY [--hold-ms N] [OUTDIR]
keyPressArguments :: [String] -> Maybe (Key, HoldMs, Maybe FilePath)
keyPressArguments arguments = case arguments of
  [name] -> withKey name defaultHold Nothing
  [name, "--hold-ms", value] -> hold value >>= \ms -> withKey name ms Nothing
  [name, "--hold-ms", value, directory] -> hold value >>= \ms -> withKey name ms (Just directory)
  [name, directory] | take 2 directory /= "--" -> withKey name defaultHold (Just directory)
  _ -> Nothing
  where
    withKey name ms directory = (\key -> (key, ms, directory)) <$> parseKey name
    hold value = case reads value of
      [(ms, "")] | all (`elem` ['0'..'9']) value -> either (const Nothing) Just (mkHold ms)
      _ -> Nothing

-- | Reads of the table pointer, callback slot, both notification cells and
-- the output descriptor; two bootstrap publications with their output reads;
-- the descriptor restore and the final slot read.
keyPressExchanges :: [Exchange]
keyPressExchanges =
  replicate 4 (ReadExchange 4) ++ [ReadExchange 8]
  ++ concat (replicate 2 (bootstrapExchanges ++ [ReadExchange 8]))
  ++ verifiedWriteExchanges 8 ++ [ReadExchange 4]

keyPressJournalCapBytes :: Int
keyPressJournalCapBytes = ramJournalCapFor keyPressExchanges

keyPressDeadlineMs :: HoldMs -> Int
keyPressDeadlineMs (HoldMs ms) =
  transferTimeoutMs * (4 + length (concatMap exchangeTransfers (sessionExchanges keyPressExchanges))) + ms

keyPressResultLine :: Key -> HoldMs -> KeyPressOutcome -> String
keyPressResultLine key (HoldMs ms) outcome = case outcome of
  KeyPressed -> "press-key: "++keyName key++";published="++hex32 (inputCodeWord (pressCode key))++","++hex32 (inputCodeWord (releaseCode key))
    ++";hold-ms="++show ms++";callback slot and output descriptor restored"
  KeyPressRefused reason -> "press-key refused: "++reason
  KeyPressUncertain reason -> "press-key stopped after a camera write: "++reason

data Phase = NoWrite | BeforePress | PressPublished | Released | Completed deriving (Eq, Show)

runKeyPress :: Key -> HoldMs -> Clock -> UsbApi -> FilePath -> IO KeyPressOutcome
runKeyPress key hold clock api directory = do
  session <- newSession clock api directory keyPressJournalCapBytes (keyPressDeadlineMs hold)
  held <- newHeld
  phase <- newIORef NoWrite
  opened <- newIORef Nothing
  result <- try $ mask $ \restore -> restore $ do
    live <- openLive session held
    writeIORef opened (Just live)
    _ <- identityAndGate live
    slot <- preflightSlot live
    requireWord live keyNotificationSink keyNotificationDispatcher
      "key notification cell does not hold dispatch_device_notification; startup has not completed"
    requireWord live deviceNotificationCallback deviceNotificationRouter
      "device-notification cell does not hold the stock router"
    descriptor <- readMemory live queryOutputAddress 8
    note session "key-press-plan" ("key="++keyName key++";press="++hex32 (inputCodeWord (pressCode key))
      ++";release="++hex32 (inputCodeWord (releaseCode key))++";hold-ms="++show (holdMilliseconds hold)
      ++";bootstrap="++P.hexBytes (B.unpack keyEventBootstrapBytes))
    writeIORef phase BeforePress
    pressStatus <- publish session live (pressCode key)
    writeIORef phase PressPublished
    pauseMs clock (holdMilliseconds hold)
    releaseStatus <- publish session live (releaseCode key)
    writeIORef phase Released
    writeVerified live queryOutputAddress descriptor
    slotAfter <- wordOf <$> readMemory live callbackSlotAddress 4
    unless (slotAfter == unWordValue slot) (P.reject "callback slot differs from its preflight word")
    writePrivateBytes (directory </> "key-press.json") (encodeCanonical (resultValue pressStatus releaseStatus) <> C.pack "\n")
    note session "key-press-complete" (keyName key)
    writeIORef phase Completed
  stopped <- readIORef phase
  liveForCleanup <- if stopped `elem` [NoWrite, Completed] then readIORef opened else pure Nothing
  cleanupFailures <- cleanupHost held api liveForCleanup
  case (result, cleanupFailures) of
    (_, failure:_) -> pure (KeyPressUncertain ("cleanup uncertain: "++failure))
    (Right (), []) -> pure KeyPressed
    (Left (failure::SomeException), []) -> do
      let message = displayException failure ++ ";" ++ phaseText stopped
      _ <- try (recordWithin keyPressJournalCapBytes directory "key-press-stop" message) :: IO (Either SomeException ())
      pure (if stopped == NoWrite then KeyPressRefused message else KeyPressUncertain message)
  where
    phaseText stopped = case stopped of
      NoWrite -> "no camera write sent"
      BeforePress -> "no press published"
      PressPublished -> "press published, release not; the camera may treat "++keyName key++" as held until that control is pressed and released or the battery is removed"
      Released -> "press and release published"
      Completed -> "press and release published; descriptor and slot verified"
    resultValue :: Word32 -> Word32 -> Value
    resultValue pressStatus releaseStatus = object
      [ "schema" .= (1 :: Int), "key" .= keyName key
      , "press_code" .= hex32 (inputCodeWord (pressCode key)), "release_code" .= hex32 (inputCodeWord (releaseCode key))
      , "press_status" .= hex32 pressStatus, "release_status" .= hex32 releaseStatus
      , "hold_ms" .= holdMilliseconds hold, "entry" .= hex32 (unAddress keyEventEntry) ]

requireWord :: Live -> Address -> Word32 -> String -> IO ()
requireWord live address expected message = do
  actual <- wordOf <$> readMemory live address 4
  unless (actual == expected) (P.reject (message++": "++hex32 (unAddress address)++" reads "++hex32 actual++", expected "++hex32 expected))

-- | One key_release_event call; the status the stock entry returned.
publish :: Session -> Live -> InputCode -> IO Word32
publish session live (InputCode code) = do
  reply <- bootstrapCall live keyEventBootstrapBytes code
  requireGenericCallbackReply reply
  output <- readMemory live queryOutputAddress 8
  let status = wordOf output
      core = wordOf (B.drop 4 output)
  note session "key-event" ("code="++hex32 code++";status="++hex32 status++";core="++hex32 core)
  unless (core == cpu0Identity) (P.reject ("bootstrap ran with identity "++hex32 core++", not CPU0; key_release_event was not called"))
  unless (status == 0) (P.reject ("key_release_event("++hex32 code++") returned "++hex32 status))
  pure status
