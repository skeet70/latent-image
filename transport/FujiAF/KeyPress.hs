{-# LANGUAGE OverloadedStrings #-}
-- | press-key: one stock X-M1 1.50 button press and its release, published
-- through the key scanner's post-debounce entry key_release_event
-- (0x006a1c50) by a request-buffer bootstrap on the ff80 query callback, two
-- bootstrap queries under one callback retarget.
-- reports/key-press-injection.md records the evidence and the review request.
module FujiAF.KeyPress
  ( Key(..), keys, keyName, parseKey
  , InputCode(..), pressCode, releaseCode
  , HoldMs, holdMilliseconds, mkHold, defaultHold
  , keyEventEntry, keyEventBootstrapBytes, KeyPathEntry(..), keyPathEntries
  , keyNotificationSink, keyNotificationDispatcher, deviceNotificationCallback, deviceNotificationRouter
  , KeyPressOutcome(..), PressInterval(..), intervalMicroseconds, pressToReleaseBoundMs, PublicationState(..), runKeyPress, keyPressArguments, keyPressJournalCapBytes, keyPressResultLine
  ) where

import Control.Exception (SomeException, displayException, mask, try)
import Control.Monad (forM_, unless, when)
import Data.Aeson (Value, object, (.=))
import Data.Bits ((.&.), (.|.), shiftR, testBit)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.IORef
import Data.Word (Word8, Word32, Word64)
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

-- | Host time from the press query's reply to the release query, inside the
-- press-to-release bound.
newtype HoldMs = HoldMs Int deriving (Eq, Show)

holdMilliseconds :: HoldMs -> Int
holdMilliseconds (HoldMs ms) = ms

mkHold :: Int -> Either String HoldMs
mkHold ms
  | ms >= 50 && ms <= 1000 = Right (HoldMs ms)
  | otherwise = Left "--hold-ms must be 50..1000"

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

-- | A function a published event runs through and its first two instruction
-- words, byte-read from image 4 (base 0x0061c400, SHA-256
-- f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16). A
-- RAM-push hook replaces those two words.
data KeyPathEntry = KeyPathEntry { pathEntryName :: String, pathEntryAddress :: Address, pathEntryWords :: (Word32, Word32) }

keyPathEntries :: [KeyPathEntry]
keyPathEntries =
  [ KeyPathEntry "key_release_event" keyEventEntry (0xe92d4830, 0xe28db00c)
  , KeyPathEntry "key_release_notification" (Address 0x006a1b40) (0xe92d4830, 0xe28db00c)
  , KeyPathEntry "dispatch_device_notification" (Address keyNotificationDispatcher) (0xe92d4800, 0xe28db004)
  , KeyPathEntry "device_notification_router" (Address deviceNotificationRouter) (0xe92d4830, 0xe28db00c) ]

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

-- | What a stop after the first camera write leaves published. A bootstrap
-- query that was sent may have run key_release_event whatever its reply.
data PublicationState
  = NothingPublished
  | PressMayBePublished
  | PressPublished
  | ReleaseMayBePublished
  | BothPublished
  deriving (Eq, Show)

-- | The longest session-clock time from the start of the press query to the
-- release query's reply. The UI's MENU/OK long-press timer (FUN_00d0bbec) is
-- 2,700 ms; a transfer that would end later is a stop.
pressToReleaseBoundMs :: Int
pressToReleaseBoundMs = 2000

-- | Host time from the start of the press query to the release query's
-- reply, which bounds the time between the two key_release_event calls.
newtype PressInterval = PressInterval Word64 deriving (Eq, Show)

intervalMicroseconds :: PressInterval -> Word64
intervalMicroseconds (PressInterval ns) = ns `div` 1000

data KeyPressOutcome
  = KeyPressed PressInterval
  | KeyPressRefused String
  | KeyPressUncertain PublicationState String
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

-- | Reads of the table pointer, callback slot, both notification cells, the
-- key-path entry words and the output descriptor; the bootstrap sequence with
-- the press query, the press output read, the descriptor restore, the
-- release query and the release output read; the descriptor restore and the
-- final slot read.
keyPressExchanges :: [Exchange]
keyPressExchanges =
  replicate 4 (ReadExchange 4) ++ map (const (ReadExchange 8)) keyPathEntries ++ [ReadExchange 8]
  ++ bootstrapExchanges ++ [PaddedReadExchange 8, PaddedWriteExchange, PaddedQueryExchange 32, PaddedReadExchange 8]
  ++ verifiedWriteExchanges 8 ++ [ReadExchange 4]

keyPressJournalCapBytes :: Int
keyPressJournalCapBytes = ramJournalCapFor keyPressExchanges

keyPressDeadlineMs :: HoldMs -> Int
keyPressDeadlineMs (HoldMs ms) =
  transferTimeoutMs * (4 + length (concatMap exchangeTransfers (sessionExchanges keyPressExchanges))) + ms

keyPressResultLine :: Key -> HoldMs -> KeyPressOutcome -> String
keyPressResultLine key (HoldMs ms) outcome = case outcome of
  KeyPressed interval -> "press-key: "++keyName key++";published="++hex32 (inputCodeWord (pressCode key))++","++hex32 (inputCodeWord (releaseCode key))
    ++";hold-ms="++show ms++";press-to-release-us="++show (intervalMicroseconds interval)
    ++";callback slot and output descriptor restored"
  KeyPressRefused reason -> "press-key refused: "++reason
  KeyPressUncertain state reason -> "press-key stopped after a camera write: "++publicationText key state++";"++reason

publicationText :: Key -> PublicationState -> String
publicationText key state = case state of
  NothingPublished -> "no key event published"
  PressMayBePublished -> "press may have been published, release not sent; treat "++keyName key++" as held"
  PressPublished -> "press published, release not sent; "++keyName key++" is held until that control is pressed and released or the battery is removed"
  ReleaseMayBePublished -> "press published, release may not have been published; treat "++keyName key++" as held"
  BothPublished -> "press and release published"

data Progress = NoWrite | Writing PublicationState | Completed deriving (Eq, Show)

runKeyPress :: Key -> HoldMs -> Clock -> UsbApi -> FilePath -> IO KeyPressOutcome
runKeyPress key hold clock api directory = do
  session <- newSession clock api directory keyPressJournalCapBytes (keyPressDeadlineMs hold)
  held <- newHeld
  progress <- newIORef NoWrite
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
    forM_ keyPathEntries $ \(KeyPathEntry name address (first, second)) -> do
      words' <- readMemory live address 8
      unless (words' == B.pack (word32le first ++ word32le second))
        (P.reject (name++" at "++hex32 (unAddress address)++" reads "++P.hexBytes (B.unpack words')++", not its stock entry words; a payload hooks the key path"))
    descriptor <- readMemory live queryOutputAddress 8
    note session "key-press-plan" ("key="++keyName key++";press="++hex32 (inputCodeWord (pressCode key))
      ++";release="++hex32 (inputCodeWord (releaseCode key))++";hold-ms="++show (holdMilliseconds hold)
      ++";bound-ms="++show pressToReleaseBoundMs++";bootstrap="++P.hexBytes (B.unpack keyEventBootstrapBytes))
    writeIORef progress (Writing NothingPublished)
    (pressStatus, releaseStatus, interval) <- withBootstrapRetarget live keyEventBootstrapBytes $ \retarget -> do
      pressStart <- nowNS clock
      let deadline = pressStart + fromIntegral pressToReleaseBoundMs * 1000000
          critical = bootstrapBy retarget deadline
      writeIORef progress (Writing PressMayBePublished)
      requireGenericCallbackReply =<< bootstrapQuery critical (inputCodeWord (pressCode key))
      pressReplied <- nowNS clock
      pressStatus <- outcomeOf session critical progress (pressCode key) NothingPublished
      writeIORef progress (Writing PressPublished)
      bootstrapOutputRestore critical
      restored <- nowNS clock
      let msBetween from to = fromIntegral ((to - min to from) `div` 1000000) :: Int
          holdLeft = holdMilliseconds hold - msBetween pressReplied restored
          releaseRoom = msBetween restored deadline - msBetween pressStart pressReplied
      pauseMs clock (max 0 (min holdLeft releaseRoom))
      beforeRelease <- nowNS clock
      unless (beforeRelease < deadline)
        (P.reject ("press-to-release bound of "++show pressToReleaseBoundMs++" ms reached before the release query; release not sent"))
      writeIORef progress (Writing ReleaseMayBePublished)
      requireGenericCallbackReply =<< bootstrapQuery critical (inputCodeWord (releaseCode key))
      releaseReplied <- nowNS clock
      unless (releaseReplied < deadline)
        (P.reject ("release reply captured "++show ((releaseReplied - pressStart) `div` 1000)++" us after the press query started, at or past the "
          ++show pressToReleaseBoundMs++" ms bound"))
      releaseStatus <- outcomeOf session retarget progress (releaseCode key) PressPublished
      writeIORef progress (Writing BothPublished)
      pure (pressStatus, releaseStatus, PressInterval (releaseReplied - pressStart))
    note session "key-press-interval" ("press-to-release-us="++show (intervalMicroseconds interval))
    writeVerified live queryOutputAddress descriptor
    slotAfter <- wordOf <$> readMemory live callbackSlotAddress 4
    unless (slotAfter == unWordValue slot) (P.reject "callback slot differs from its preflight word")
    writePrivateBytes (directory </> "key-press.json") (encodeCanonical (resultValue pressStatus releaseStatus interval) <> C.pack "\n")
    note session "key-press-complete" (keyName key)
    writeIORef progress Completed
    pure interval
  stopped <- readIORef progress
  liveForCleanup <- if stopped `elem` [NoWrite, Completed] then readIORef opened else pure Nothing
  cleanupFailures <- cleanupHost held api liveForCleanup
  let stateAt = case stopped of
        Writing state -> state
        Completed -> BothPublished
        NoWrite -> NothingPublished
  case (result, cleanupFailures) of
    (_, failure:_) -> pure (KeyPressUncertain stateAt ("cleanup uncertain: "++failure))
    (Right interval, []) -> pure (KeyPressed interval)
    (Left (failure::SomeException), []) -> do
      let message = displayException failure
          outcome = if stopped == NoWrite then KeyPressRefused (message++";no camera write sent") else KeyPressUncertain stateAt message
      _ <- try (recordWithin keyPressJournalCapBytes directory "key-press-stop" (keyPressResultLine key hold outcome)) :: IO (Either SomeException ())
      pure outcome
  where
    resultValue :: Word32 -> Word32 -> PressInterval -> Value
    resultValue pressStatus releaseStatus interval = object
      [ "schema" .= (2 :: Int), "key" .= keyName key
      , "press_code" .= hex32 (inputCodeWord (pressCode key)), "release_code" .= hex32 (inputCodeWord (releaseCode key))
      , "press_status" .= hex32 pressStatus, "release_status" .= hex32 releaseStatus
      , "hold_ms" .= holdMilliseconds hold, "press_to_release_us" .= intervalMicroseconds interval
      , "press_to_release_bound_ms" .= pressToReleaseBoundMs
      , "entry" .= hex32 (unAddress keyEventEntry) ]

requireWord :: Live -> Address -> Word32 -> String -> IO ()
requireWord live address expected message = do
  actual <- wordOf <$> readMemory live address 4
  unless (actual == expected) (P.reject (message++": "++hex32 (unAddress address)++" reads "++hex32 actual++", expected "++hex32 expected))

-- | The {status, identity} the last bootstrap call stored. An identity with
-- bit 12 set skipped the call and a nonzero status sent nothing, so either
-- sets the progress to `unsent`.
outcomeOf :: Session -> BootstrapRetarget -> IORef Progress -> InputCode -> PublicationState -> IO Word32
outcomeOf session retarget progress (InputCode code) unsent = do
  output <- bootstrapOutputRead retarget
  let status = wordOf output
      core = wordOf (B.drop 4 output)
  note session "key-event" ("code="++hex32 code++";status="++hex32 status++";core="++hex32 core)
  unless (core == cpu0Identity) $ do
    when (testBit core 12) (writeIORef progress (Writing unsent))
    P.reject ("bootstrap ran with identity "++hex32 core++", not CPU0 "++hex32 cpu0Identity
      ++(if testBit core 12 then "; key_release_event was not called" else "; bit 12 is clear, so key_release_event was called"))
  unless (status == 0) $ do
    writeIORef progress (Writing unsent)
    P.reject ("key_release_event("++hex32 code++") returned "++hex32 status++"; dispatch_send_message sent nothing")
  pure status
