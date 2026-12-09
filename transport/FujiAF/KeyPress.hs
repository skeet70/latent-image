{-# LANGUAGE OverloadedStrings #-}
-- | press-key: one stock X-M1 1.50 control gesture, its scanner events
-- published through key_release_event (0x006a1c50), or for the full shutter
-- press through key_release_notification (0x006a1b40), by a request-buffer
-- bootstrap on the ff80 query callback, every event under one callback
-- retarget. reports/key-press-injection.md records the evidence and the
-- review request.
module FujiAF.KeyPress
  ( Key(..), keys, keyName, parseKey
  , InputCode(..), Entry(..), Gesture(..), gesture, keyCodes, keyHolds
  , HoldMs, holdMilliseconds, mkHold, defaultHold
  , keyEventEntry, keyNotificationEntry, bootstrapBytesFor, keyEventBootstrapBytes, keyNotificationBootstrapBytes
  , KeyPathEntry(..), keyPathEntries
  , keyNotificationSink, keyNotificationDispatcher, deviceNotificationCallback, deviceNotificationRouter
  , KeyPressOutcome(..), PressInterval(..), intervalMicroseconds, gestureBoundMs
  , PublicationState(..), nothingPublished
  , runKeyPress, keyPressArguments, keyPressJournalCapBytes, keyPressResultLine
  ) where

import Control.Exception (SomeException, displayException, mask, try)
import Control.Monad (forM, forM_, unless, when)
import Data.Aeson (Value, object, (.=))
import Data.Bits ((.&.), (.|.), shiftR, testBit)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.IORef
import Data.List (intercalate)
import Data.Word (Word8, Word32, Word64)
import Numeric (showHex)
import System.FilePath ((</>))
import FujiAF.JSON (encodeCanonical)
import FujiAF.RamPush
import FujiAF.Transport
import qualified FujiAF.Broker as P

-- | The controls this operation presses: every button row of the image-4
-- input table at 0x00828120 and both command dials. MENU and OK are one
-- button on the X-M1, as are DISP and BACK; the half-press is shutter stage
-- S1 and the shutter is S1 then S2. The sub-command dial is the push dial
-- whose codes are the CMDL family; the main command dial is the DIAL family.
data Key
  = KeyMenuOk | KeyUp | KeyDown | KeyLeft | KeyRight | KeyDispBack
  | KeyHalfPress | KeyShutter
  | KeyPlay | KeyQ | KeyFn | KeyMovie | KeySubdialPush
  | KeyDialUp | KeyDialDown | KeySubdialLeft | KeySubdialRight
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
  KeyShutter -> "shutter"
  KeyPlay -> "play"
  KeyQ -> "q"
  KeyFn -> "fn"
  KeyMovie -> "movie"
  KeySubdialPush -> "subdial-push"
  KeyDialUp -> "dial-up"
  KeyDialDown -> "dial-down"
  KeySubdialLeft -> "subdial-left"
  KeySubdialRight -> "subdial-right"

parseKey :: String -> Maybe Key
parseKey name = lookup name [(keyName key, key) | key <- keys]

-- | A scanner input code as key_release_event takes it.
newtype InputCode = InputCode { inputCodeWord :: Word32 } deriving (Eq, Show)

-- | The stock function the bootstrap calls with the event code.
data Entry = KeyReleaseEvent | KeyReleaseNotification deriving (Eq, Show)

-- | The events of one gesture: those published before the hold and those
-- after it. A gesture with no events after the hold is a single dial step.
data Gesture = Gesture { gestureEntry :: Entry, gestureDown :: [InputCode], gestureUp :: [InputCode] }
  deriving (Eq, Show)

-- | Codes from the image-4 named-key table at 0x007a018c, bound to the
-- physical controls in reports/input-map-150.md section 4 (E-PRESS-MAP-150).
-- A button publishes its code and the code plus 0x80. The dial codes are
-- the ones the dial scanners at 0x006a3c58 and 0x006a3d98 pass to
-- key_release_notification(code, 0) from the tables at 0x007cb200 and
-- 0x007cb240. The shutter publishes S1, S2, then their releases in the
-- order key_consume_pending enforces; its S2 press goes through
-- key_release_notification because key_release_event(8) also sets the S1
-- row's stable byte when S1 is not held in the driver table.
gesture :: Key -> Gesture
gesture key = case key of
  KeyMenuOk -> button 0x01
  KeyUp -> button 0x02
  KeyDown -> button 0x03
  KeyLeft -> button 0x04
  KeyRight -> button 0x05
  KeyDispBack -> button 0x09
  KeyHalfPress -> button 0x07
  KeyShutter -> Gesture KeyReleaseNotification (codes [0x07, 0x08]) (codes [0x88, 0x87])
  KeyPlay -> button 0x0b
  KeyQ -> button 0x32
  KeyFn -> button 0x28
  KeyMovie -> button 0x34
  KeySubdialPush -> button 0x2b
  KeyDialUp -> step 0x1d
  KeyDialDown -> step 0x1e
  KeySubdialLeft -> step 0x2c
  KeySubdialRight -> step 0x2d
  where
    codes = map InputCode
    button code = Gesture KeyReleaseEvent [InputCode code] [InputCode (code .|. 0x80)]
    step code = Gesture KeyReleaseEvent [InputCode code] []

-- | Every event of the gesture in publication order.
keyCodes :: Key -> [InputCode]
keyCodes key = gestureDown g ++ gestureUp g where g = gesture key

-- | A gesture with events after the hold; a dial step takes no hold.
keyHolds :: Key -> Bool
keyHolds = not . null . gestureUp . gesture

-- | The longest session-clock time from the start of the first event's query
-- to the last event's reply. The UI's MENU/OK long-press timer
-- (FUN_00d0bbec) is 2,700 ms; the shutter's four events take longer on the
-- body and its controls arm no such timer.
gestureBoundMs :: Key -> Int
gestureBoundMs KeyShutter = 4000
gestureBoundMs _ = 2000

-- | Host time from the last pre-hold event's reply to the first post-hold
-- event's query, inside the gesture's bound.
newtype HoldMs = HoldMs Int deriving (Eq, Show)

holdMilliseconds :: HoldMs -> Int
holdMilliseconds (HoldMs ms) = ms

mkHold :: Int -> Either String HoldMs
mkHold ms
  | ms >= 50 && ms <= 1000 = Right (HoldMs ms)
  | otherwise = Left "--hold-ms must be 50..1000"

defaultHold :: HoldMs
defaultHold = HoldMs 100

-- | key_release_event: for every code of a gesture with this entry it calls
-- key_release_notification(code, 0) and returns that call's status.
keyEventEntry :: Address
keyEventEntry = Address 0x006a1c50

-- | key_release_notification(code, value): the S1/S2 trace operations, the
-- dial counters, then the cell at keyNotificationSink with {code, value}.
keyNotificationEntry :: Address
keyNotificationEntry = Address 0x006a1b40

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
  , KeyPathEntry "key_release_notification" keyNotificationEntry (0xe92d4830, 0xe28db00c)
  , KeyPathEntry "dispatch_device_notification" (Address keyNotificationDispatcher) (0xe92d4800, 0xe28db004)
  , KeyPathEntry "device_notification_router" (Address deviceNotificationRouter) (0xe92d4830, 0xe28db00c) ]

-- | The allocator bootstrap with its BLEQ retargeted: on CPU0 it calls
-- key_release_event(tag) and stores {status, CP14 identity} at the output
-- descriptor r1 names; elsewhere it stores {tag, identity} without the call.
keyEventBootstrapBytes :: B.ByteString
keyEventBootstrapBytes = bootstrapCalling 0xe3140a01 keyEventEntry  -- tst r4, #0x1000

-- | keyEventBootstrapBytes with word 3 `ands r1, r4, #0x1000`, which sets the
-- same flags and leaves r1 = 0 on CPU0, and the BLEQ to
-- key_release_notification, so the call is key_release_notification(tag, 0).
keyNotificationBootstrapBytes :: B.ByteString
keyNotificationBootstrapBytes = bootstrapCalling 0xe2141a01 keyNotificationEntry  -- ands r1, r4, #0x1000

bootstrapFor :: Entry -> B.ByteString
bootstrapFor KeyReleaseEvent = keyEventBootstrapBytes
bootstrapFor KeyReleaseNotification = keyNotificationBootstrapBytes

bootstrapBytesFor :: Key -> B.ByteString
bootstrapBytesFor = bootstrapFor . gestureEntry . gesture

entryAddress :: Entry -> Address
entryAddress KeyReleaseEvent = keyEventEntry
entryAddress KeyReleaseNotification = keyNotificationEntry

bootstrapCalling :: Word32 -> Address -> B.ByteString
bootstrapCalling test target = B.pack (concatMap word32le
  [ 0xe92d4032  -- push {r1, r4, r5, lr}
  , 0xe1a05001  -- mov r5, r1
  , 0xee124e10  -- mrc p14, 0, r4, c2, c0, 0
  , test
  , 0x0b000000 .|. (((unAddress target - 0x01469b30 - 8) `shiftR` 2) .&. 0x00ffffff)  -- bleq target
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

-- | What a stop after the first camera write leaves published: the events
-- whose output confirmed them, in order, and the event whose query was sent
-- without a confirming output. A bootstrap query that was sent may have run
-- its call whatever its reply.
data PublicationState = PublicationState
  { statePublished :: [InputCode]
  , statePossiblyPublished :: Maybe InputCode
  } deriving (Eq, Show)

nothingPublished :: PublicationState
nothingPublished = PublicationState [] Nothing

-- | Host time from the start of the first event's query to the last event's
-- reply, which bounds the time between the first and the last call.
newtype PressInterval = PressInterval Word64 deriving (Eq, Show)

intervalMicroseconds :: PressInterval -> Word64
intervalMicroseconds (PressInterval ns) = ns `div` 1000

data KeyPressOutcome
  = KeyPressed PressInterval
  | KeyPressRefused String
  | KeyPressUncertain PublicationState String
  deriving (Eq, Show)

-- | KEY [--hold-ms N] [OUTDIR]; a dial step takes no hold.
keyPressArguments :: [String] -> Maybe (Key, HoldMs, Maybe FilePath)
keyPressArguments arguments = case arguments of
  [name] -> withKey name Nothing Nothing
  [name, "--hold-ms", value] -> hold value >>= \ms -> withKey name (Just ms) Nothing
  [name, "--hold-ms", value, directory] -> hold value >>= \ms -> withKey name (Just ms) (Just directory)
  [name, directory] | take 2 directory /= "--" -> withKey name Nothing (Just directory)
  _ -> Nothing
  where
    withKey name ms directory = do
      key <- parseKey name
      case ms of
        Just requested | keyHolds key -> Just (key, requested, directory)
                       | otherwise -> Nothing
        Nothing -> Just (key, defaultHold, directory)
    hold value = case reads value of
      [(ms, "")] | all (`elem` ['0'..'9']) value -> either (const Nothing) Just (mkHold ms)
      _ -> Nothing

-- | Reads of the table pointer, callback slot, both notification cells, the
-- key-path entry words and the output descriptor; the bootstrap sequence
-- with the first event's query; per event its output read, and per later
-- event the descriptor restore and its query; the descriptor restore and the
-- final slot read.
keyPressExchanges :: Key -> [Exchange]
keyPressExchanges key =
  replicate 4 (ReadExchange 4) ++ map (const (ReadExchange 8)) keyPathEntries ++ [ReadExchange 8]
  ++ bootstrapExchanges ++ [PaddedReadExchange 8]
  ++ concat (replicate (length (keyCodes key) - 1) [PaddedWriteExchange, PaddedQueryExchange 32, PaddedReadExchange 8])
  ++ verifiedWriteExchanges 8 ++ [ReadExchange 4]

keyPressJournalCapBytes :: Key -> Int
keyPressJournalCapBytes = ramJournalCapFor . keyPressExchanges

keyPressDeadlineMs :: Key -> HoldMs -> Int
keyPressDeadlineMs key (HoldMs ms) =
  transferTimeoutMs * (4 + length (concatMap exchangeTransfers (sessionExchanges (keyPressExchanges key)))) + ms

codesText :: [InputCode] -> String
codesText = intercalate "," . map (hex32 . inputCodeWord)

keyPressResultLine :: Key -> HoldMs -> KeyPressOutcome -> String
keyPressResultLine key (HoldMs ms) outcome = case outcome of
  KeyPressed interval -> "press-key: "++keyName key++";published="++codesText (keyCodes key)
    ++(if keyHolds key then ";hold-ms="++show ms else "")++";interval-us="++show (intervalMicroseconds interval)
    ++";callback slot and output descriptor restored"
  KeyPressRefused reason -> "press-key refused: "++reason
  KeyPressUncertain state reason -> "press-key stopped after a camera write: "++publicationText key state++";"++reason

publicationText :: Key -> PublicationState -> String
publicationText key (PublicationState done possible) =
  "published="++(if null done then "none" else codesText done)
  ++maybe "" (\code -> ";possibly published="++hex32 (inputCodeWord code)) possible
  ++(if held then ";treat "++keyName key++" as held until that control is pressed and released or the battery is removed" else "")
  where
    g = gesture key
    reached = done ++ maybe [] pure possible
    held = keyHolds key && any (`elem` gestureDown g) reached && not (all (`elem` done) (gestureUp g))

data Progress = NoWrite | Writing PublicationState | Completed deriving (Eq, Show)

runKeyPress :: Key -> HoldMs -> Clock -> UsbApi -> FilePath -> IO KeyPressOutcome
runKeyPress key hold clock api directory = do
  session <- newSession clock api directory cap (keyPressDeadlineMs key hold)
  held <- newHeld
  progress <- newIORef NoWrite
  confirmed <- newIORef []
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
    note session "key-press-plan" ("key="++keyName key++";events="++codesText (keyCodes key)
      ++";entry="++hex32 (unAddress (entryAddress (gestureEntry g)))
      ++(if keyHolds key then ";hold-ms="++show (holdMilliseconds hold) else "")
      ++";bound-ms="++show bound++";bootstrap="++P.hexBytes (B.unpack (bootstrapFor (gestureEntry g))))
    writeIORef progress (Writing nothingPublished)
    (statuses, interval) <- withBootstrapRetarget live (bootstrapFor (gestureEntry g)) $ \retarget -> do
      start <- nowNS clock
      let deadline = start + fromIntegral bound * 1000000
          critical = bootstrapBy retarget deadline
          msBetween from to = fromIntegral ((to - min to from) `div` 1000000) :: Int
          publish code final = do
            done <- readIORef confirmed
            sending <- nowNS clock
            unless (sending < deadline)
              (P.reject ("gesture bound of "++show bound++" ms reached before "++hex32 (inputCodeWord code)++"; not sent"))
            writeIORef progress (Writing (PublicationState done (Just code)))
            requireGenericCallbackReply =<< bootstrapQuery critical (inputCodeWord code)
            replied <- nowNS clock
            when final $ unless (replied < deadline)
              (P.reject ("last reply captured "++show ((replied - start) `div` 1000)++" us after the first query started, at or past the "
                ++show bound++" ms bound"))
            status <- outcomeOf session (if final then retarget else critical) progress code (PublicationState done Nothing)
            modifyIORef' confirmed (++ [code])
            writeIORef progress (Writing (PublicationState (done ++ [code]) Nothing))
            unless final (bootstrapOutputRestore critical)
            restored <- nowNS clock
            pure (status, sending, replied, restored)
          downs = gestureDown g
          ups = gestureUp g
      downResults <- forM (zip [1 :: Int ..] downs) $ \(index, code) -> publish code (null ups && index == length downs)
      upResults <- case (ups, downResults, reverse downResults) of
        (_ : _, (_, firstSent, firstReplied, firstRestored) : _, (_, _, lastReplied, lastRestored) : _) -> do
          let query = msBetween firstSent firstReplied
              cycleMs = msBetween firstSent firstRestored
              holdLeft = holdMilliseconds hold - msBetween lastReplied lastRestored
              room = msBetween lastRestored deadline - (length ups * query + (length ups - 1) * (cycleMs - query))
          pauseMs clock (max 0 (min holdLeft room))
          forM (zip [1 :: Int ..] ups) $ \(index, code) -> publish code (index == length ups)
        _ -> pure []
      let results = downResults ++ upResults
      case (results, reverse results) of
        ((_, firstSent, _, _) : _, (_, _, finalReplied, _) : _) ->
          pure (zip (keyCodes key) [status | (status, _, _, _) <- results], PressInterval (finalReplied - firstSent))
        _ -> P.reject "gesture has no events"
    note session "key-press-interval" ("interval-us="++show (intervalMicroseconds interval))
    writeVerified live queryOutputAddress descriptor
    slotAfter <- wordOf <$> readMemory live callbackSlotAddress 4
    unless (slotAfter == unWordValue slot) (P.reject "callback slot differs from its preflight word")
    writePrivateBytes (directory </> "key-press.json") (encodeCanonical (resultValue statuses interval) <> C.pack "\n")
    note session "key-press-complete" (keyName key)
    writeIORef progress Completed
    pure interval
  stopped <- readIORef progress
  liveForCleanup <- if stopped `elem` [NoWrite, Completed] then readIORef opened else pure Nothing
  cleanupFailures <- cleanupHost session held liveForCleanup
  let stateAt = case stopped of
        Writing state -> state
        Completed -> PublicationState (keyCodes key) Nothing
        NoWrite -> nothingPublished
  case (result, cleanupFailures) of
    (_, failure:_) -> pure (KeyPressUncertain stateAt ("cleanup uncertain: "++failure))
    (Right interval, []) -> pure (KeyPressed interval)
    (Left (failure::SomeException), []) -> do
      let message = displayException failure
          outcome = if stopped == NoWrite then KeyPressRefused (message++";no camera write sent") else KeyPressUncertain stateAt message
      _ <- try (recordWithin cap directory "key-press-stop" (keyPressResultLine key hold outcome)) :: IO (Either SomeException ())
      pure outcome
  where
    g = gesture key
    bound = gestureBoundMs key
    cap = keyPressJournalCapBytes key
    resultValue :: [(InputCode, Word32)] -> PressInterval -> Value
    resultValue statuses interval = object
      [ "schema" .= (3 :: Int), "key" .= keyName key
      , "events" .= [object ["code" .= hex32 (inputCodeWord code), "status" .= hex32 status] | (code, status) <- statuses]
      , "hold_ms" .= (if keyHolds key then Just (holdMilliseconds hold) else Nothing)
      , "interval_us" .= intervalMicroseconds interval, "bound_ms" .= bound
      , "entry" .= hex32 (unAddress (entryAddress (gestureEntry g))) ]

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
      ++(if testBit core 12 then "; the stock entry was not called" else "; bit 12 is clear, so the stock entry was called"))
  unless (status == 0) $ do
    writeIORef progress (Writing unsent)
    P.reject ("event "++hex32 code++" returned "++hex32 status++"; dispatch_send_message sent nothing")
  pure status
