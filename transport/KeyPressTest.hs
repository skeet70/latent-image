-- press-key against the key-event camera: what reaches the camera's channel 1,
-- what the run leaves in camera RAM, and where it stops.
module Main (main) where

import Control.Exception (throwIO)
import Control.Monad (forM_, unless, when)
import Data.List (isInfixOf, isPrefixOf)
import System.IO (readFile')
import Data.IORef
import qualified Data.Map.Strict as Map
import Data.Word (Word8, Word32, Word64)
import System.Directory (removeDirectoryRecursive)
import System.FilePath ((</>))
import FujiAF.KeyPress
import FujiAF.KeyPressCamera
import FujiAF.RamPush (Address(..), WordValue(..), bootstrapAddress, callbackSlotAddress, callbackStockWord, queryOutputAddress)
import FujiAF.TestScratch (scratchDirectory)
import FujiAF.Transport

check :: String -> Bool -> IO ()
check label yes = unless yes (error label)

-- | The scanner codes of reports/input-map-150.md section 4 and the dial
-- tables at 0x007cb200 and 0x007cb240, in publication order, and whether
-- the bootstrap reaches them through key_release_notification.
expectedCodes :: [(String, [Word32], Bool)]
expectedCodes =
  [ ("menu-ok",[0x01,0x81],False), ("up",[0x02,0x82],False), ("down",[0x03,0x83],False), ("left",[0x04,0x84],False)
  , ("right",[0x05,0x85],False), ("disp-back",[0x09,0x89],False), ("half-press",[0x07,0x87],False)
  , ("shutter",[0x07,0x08,0x88,0x87],True)
  , ("play",[0x0b,0x8b],False), ("q",[0x32,0xb2],False), ("fn",[0x28,0xa8],False), ("movie",[0x34,0xb4],False)
  , ("subdial-push",[0x2b,0xab],False)
  , ("dial-up",[0x1d],False), ("dial-down",[0x1e],False), ("subdial-left",[0x2c],False), ("subdial-right",[0x2d],False) ]

data Run = Run { runOutcome :: KeyPressOutcome, runCamera :: KeyEventCamera }

pressOn :: FilePath -> KeyCameraState -> Key -> HoldMs -> IO Run
pressOn root = pressWith root 0 False

pressWithTransferCost :: FilePath -> Word64 -> KeyCameraState -> Key -> HoldMs -> IO Run
pressWithTransferCost root cost = pressWith root cost False

-- | A run whose clock advances by `cost` nanoseconds on every USB transfer;
-- with `disconnectInHold` every transfer after the first nonzero pause fails
-- as a vanished device.
pressWith :: FilePath -> Word64 -> Bool -> KeyCameraState -> Key -> HoldMs -> IO Run
pressWith root cost disconnectInHold state key hold = do
  tick <- newIORef (1000000000 :: Word64)
  gone <- newIORef False
  let clock = TimedClock (atomicModifyIORef' tick (\n -> (n+1000,n)))
        (\ms -> when (disconnectInHold && ms > 0) (writeIORef gone True) >> modifyIORef' tick (+ fromIntegral ms*1000000))
      directory = root </> "session"
  ensurePrivateDirectory directory
  camera <- newKeyEventCamera state (readIORef tick)
  let api = keyCameraApi camera
      timed = api { usbTransfer = \transfer timeout -> do
        vanished <- readIORef gone
        when vanished (throwIO (ProviderFailure (-4) 0 [] ""))
        modifyIORef' tick (+cost)
        usbTransfer api transfer timeout }
  outcome <- runKeyPress key hold clock timed directory
  removeDirectoryRecursive directory
  pure (Run outcome camera)

-- | A run whose clock advances `jump` nanoseconds during the journal write
-- that follows the release query's reply: the first clock read after that
-- transfer whose journal already ends in its stage-complete record.
pressWithSlowJournal :: FilePath -> Word64 -> Key -> HoldMs -> IO Run
pressWithSlowJournal root jump key hold = do
  tick <- newIORef (1000000000 :: Word64)
  replied <- newIORef False
  jumped <- newIORef False
  let directory = root </> "session"
      journal = directory </> "journal.v1"
      now = do
        armed <- (&&) <$> readIORef replied <*> (not <$> readIORef jumped)
        when armed $ do
          records <- lines <$> readFile' journal
          when (not (null records) && "\"stage-complete\"" `isInfixOf` last records) $ do
            writeIORef jumped True
            modifyIORef' tick (+jump)
        atomicModifyIORef' tick (\n -> (n+1000,n))
      clock = TimedClock now (\ms -> modifyIORef' tick (+ fromIntegral ms*1000000))
  ensurePrivateDirectory directory
  camera <- newKeyEventCamera stockKeyCameraState (readIORef tick)
  let api = keyCameraApi camera
      timed = api { usbTransfer = \transfer timeout -> do
        result <- usbTransfer api transfer timeout
        count <- length <$> readIORef (keyCameraPublished camera)
        when ("BulkIn" `isPrefixOf` show transfer && count == length (keyCodes key)) (writeIORef replied True)
        pure result }
  outcome <- runKeyPress key hold clock timed directory
  removeDirectoryRecursive directory
  pure (Run outcome camera)

published :: Run -> IO [Word32]
published run = map (inputCodeWord . fst) <$> readIORef (keyCameraPublished (runCamera run))

entered :: Run -> IO [Word32]
entered run = map inputCodeWord <$> readIORef (keyCameraEntered (runCamera run))

ram :: Run -> Address -> Int -> IO [Word8]
ram run (Address address) count = do
  contents <- readIORef (keyCameraMemory (runCamera run))
  pure [Map.findWithDefault 0 (address+fromIntegral offset) contents | offset <- [0..count-1]]

-- | The publication state an uncertain stop reports.
uncertainAt :: KeyPressOutcome -> Maybe PublicationState
uncertainAt (KeyPressUncertain state _) = Just state
uncertainAt _ = Nothing

uncertainWith :: PublicationState -> String -> KeyPressOutcome -> Bool
uncertainWith expected text (KeyPressUncertain state reason) = state == expected && text `isInfixOf` reason
uncertainWith _ _ _ = False

refused :: KeyPressOutcome -> Bool
refused (KeyPressRefused _) = True
refused _ = False

completedWithin :: Word64 -> Word64 -> KeyPressOutcome -> Bool
completedWithin low high (KeyPressed interval) = intervalMicroseconds interval >= low && intervalMicroseconds interval <= high
completedWithin _ _ _ = False

-- | A publication state from confirmed codes and the code possibly published.
publication :: [Word32] -> Maybe Word32 -> PublicationState
publication done possible = PublicationState (map InputCode done) (InputCode <$> possible)

boundNsOf :: Key -> Word64
boundNsOf key = fromIntegral (gestureBoundMs key) * 1000000

holdOf :: Int -> HoldMs
holdOf = either error id . mkHold

main :: IO ()
main = do
  root <- scratchDirectory "fuji-af-key-press-XXXXXX"
  check "every key of the closed set is tested" (map keyName keys == [name | (name,_,_) <- expectedCodes])
  forM_ expectedCodes $ \(name,codes,throughNotification) -> do
    key <- maybe (error ("no key named "++name)) pure (parseKey name)
    let holds = length codes > 1
    run <- pressOn root stockKeyCameraState key (holdOf 250)
    check (name++" completes with the interval it observed")
      (if holds then completedWithin 250000 260000 (runOutcome run) else completedWithin 0 10000 (runOutcome run))
    publishedCodes <- published run
    check (name++" publishes its events in order") (publishedCodes == codes)
    times <- map snd <$> readIORef (keyCameraPublished (runCamera run))
    when holds $ do
      let downs = length codes `div` 2
      check (name++" holds for the requested time") (case drop (downs - 1) times of a:b:_ -> b - a >= 250000000; _ -> False)
    enteredCodes <- entered run
    notifiedCodes <- map inputCodeWord <$> readIORef (keyCameraNotified (runCamera run))
    check (name++" reaches its stock entry")
      (if throughNotification then null enteredCodes && notifiedCodes == codes else enteredCodes == codes && null notifiedCodes)
    effects <- readIORef (keyCameraSideEffects (runCamera run))
    check (name++" takes no other key_release_event branch and leaves the S1 record as it was") (null effects)
    slot <- ram run callbackSlotAddress 4
    check (name++" leaves the stock callback slot") (slot == bytes (unWordValue callbackStockWord))
    descriptor <- ram run queryOutputAddress 8
    check (name++" restores the output descriptor") (descriptor == outputDescriptorAtRest)

  slow <- pressWithTransferCost root 30000000 stockKeyCameraState KeyMenuOk (holdOf 100)
  slowTimes <- map snd <$> readIORef (keyCameraPublished (runCamera slow))
  check "at 30 ms per transfer the release reaches channel 1 within the hold plus 300 ms of the press"
    (case slowTimes of [a,b] -> b - a >= 100000000 && b - a <= 400000000; _ -> False)
  check "at 30 ms per transfer the run completes with an interval inside the bound"
    (completedWithin 100000 600000 (runOutcome slow))

  forM_ [KeyMenuOk, KeyShutter] $ \key -> forM_ [30000000, 120000000, 130000000, 180000000, 350000000] $ \cost -> do
    run <- pressWithTransferCost root cost stockKeyCameraState key (holdOf 1000)
    times <- map snd <$> readIORef (keyCameraPublished (runCamera run))
    let label = keyName key++" at "++show (cost `div` 1000000)++" ms per transfer"
        succeeded = case runOutcome run of
          KeyPressed interval -> intervalMicroseconds interval * 1000 < boundNsOf key
          _ -> False
    check (label++": a completed run reports an interval inside the bound")
      (succeeded || not (completedWithin 0 maxBound (runOutcome run)))
    check (label++": no event reaches channel 1 the bound or more after the first")
      (case times of first:rest -> all (\t -> t - first < boundNsOf key) rest; [] -> True)

  late <- pressWithTransferCost root 130000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  latePublished <- published late
  check "a release sent inside the bound whose reply ends after it is a stop with the release possibly published"
    (uncertainAt (runOutcome late) == Just (publication [0x01] (Just 0x81)) && latePublished == [0x01,0x81])

  unreleased <- pressWithTransferCost root 180000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  unreleasedPublished <- published unreleased
  check "a confirmed press whose release cannot be sent inside the bound stops with the press published and no release"
    (uncertainAt (runOutcome unreleased) == Just (publication [0x01] Nothing) && unreleasedPublished == [0x01])

  stalled <- pressWithTransferCost root 350000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  stalledPublished <- published stalled
  check "at 350 ms per transfer the run stops at the bound before the press is read, with no release sent"
    (uncertainAt (runOutcome stalled) == Just (publication [] (Just 0x01)) && stalledPublished == [0x01])

  journaled <- pressWithSlowJournal root (boundNsOf KeyMenuOk) KeyMenuOk defaultHold
  journaledPublished <- published journaled
  check "a release reply whose journal write carries the interval past the bound is a stop with the release possibly published"
    (uncertainAt (runOutcome journaled) == Just (publication [0x01] (Just 0x81)) && journaledPublished == [0x01,0x81])

  dropped <- pressWith root 0 True stockKeyCameraState KeyUp defaultHold
  droppedPublished <- published dropped
  droppedSlot <- ram dropped callbackSlotAddress 4
  check "a device lost during the hold stops with the release possibly published, warns to power off, and leaves the retargeted slot unrestored"
    (uncertainWith (publication [0x02] (Just 0x82)) "power it off now" (runOutcome dropped) && droppedPublished == [0x02]
      && droppedSlot == bytes (unAddress bootstrapAddress))

  startup <- pressOn root stockKeyCameraState { cameraNotificationSink = 0x0073ad44 } KeyMenuOk defaultHold
  writes <- readIORef (keyCameraWrites (runCamera startup))
  check "a camera still in startup is refused before any write" (refused (runOutcome startup) && writes == 0)

  router <- pressOn root stockKeyCameraState { cameraNotificationRouter = 0 } KeyMenuOk defaultHold
  routerWrites <- readIORef (keyCameraWrites (runCamera router))
  check "a replaced notification router is refused before any write" (refused (runOutcome router) && routerWrites == 0)

  -- An installed RAM push: a 0x8000-byte allocation holding the runtime and a
  -- hook's two words over the dispatcher entry 0x00bfb028.
  let allocation = (0x00c40000, take 0x8000 (cycle [0x5a, 0xa5, 0x00, 0xff, 0x13]))
      dispatcherHook = (0x00bfb028, concatMap (\value -> [fromIntegral (value `div` 256^shift) | shift <- [0..3::Int]]) [0xe51ff004, 0x00c45100 :: Word32])
  installed <- pressOn root stockKeyCameraState { cameraRam = [allocation, dispatcherHook] } KeyMenuOk defaultHold
  installedPublished <- published installed
  installedAllocation <- ram installed (Address (fst allocation)) 0x8000
  installedHook <- ram installed (Address (fst dispatcherHook)) 8
  installedSlot <- ram installed callbackSlotAddress 4
  check "with a RAM push installed outside the key path the press completes and leaves the allocation, the hook and the stock slot"
    (completedWithin 100000 110000 (runOutcome installed) && installedPublished == [0x01,0x81]
      && installedAllocation == snd allocation && installedHook == snd dispatcherHook
      && installedSlot == bytes (unWordValue callbackStockWord))

  forM_ keyPathEntries $ \(KeyPathEntry name (Address address) _) -> do
    hooked <- pressOn root stockKeyCameraState { cameraRam = [allocation, (address, snd dispatcherHook)] } KeyMenuOk defaultHold
    hookedWrites <- readIORef (keyCameraWrites (runCamera hooked))
    check ("a hook on "++name++" is refused before any write") (refused (runOutcome hooked) && hookedWrites == 0)

  unretargeted <- pressOn root stockKeyCameraState { cameraRefusedSlotWord = (== unAddress bootstrapAddress) } KeyUp defaultHold
  unretargetedEntered <- entered unretargeted
  unretargetedSlot <- ram unretargeted callbackSlotAddress 4
  check "a stop before the press query reports nothing published, enters no key event and restores the slot"
    (uncertainAt (runOutcome unretargeted) == Just nothingPublished && null unretargetedEntered && unretargetedSlot == bytes (unWordValue callbackStockWord))

  peer <- pressOn root stockKeyCameraState { cameraIdentity = const 0x5003 } KeyUp defaultHold
  peerEntered <- entered peer
  check "a press bootstrap whose identity has bit 12 set reports nothing published and sends no release"
    (uncertainAt (runOutcome peer) == Just nothingPublished && null peerEntered)

  let identityFor code other = \(InputCode word) -> if word == code then other else 0x4003
  oddPress <- pressOn root stockKeyCameraState { cameraIdentity = const 0x4002 } KeyLeft defaultHold
  oddPressPublished <- published oddPress
  check "an unrecognized bit-12-clear identity on the press reports the press as possibly published and sends no release"
    (uncertainAt (runOutcome oddPress) == Just (publication [] (Just 0x04)) && oddPressPublished == [0x04])

  oddRelease <- pressOn root stockKeyCameraState { cameraIdentity = identityFor 0x81 0x4002 } KeyMenuOk defaultHold
  oddReleasePublished <- published oddRelease
  check "an unrecognized bit-12-clear identity on the release reports the release as possibly published"
    (uncertainAt (runOutcome oddRelease) == Just (publication [0x01] (Just 0x81)) && oddReleasePublished == [0x01,0x81])

  let failing code = \(InputCode word) -> if word == code then 0xffffffc2 else 0
  exhausted <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x03 } KeyDown defaultHold
  exhaustedEntered <- entered exhausted
  exhaustedPublished <- published exhausted
  check "a press the pool refuses stops before the release and reports nothing published"
    (uncertainAt (runOutcome exhausted) == Just nothingPublished && exhaustedEntered == [0x03] && null exhaustedPublished)

  lost <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x89 } KeyDispBack defaultHold
  lostPublished <- published lost
  check "a release the pool refuses reports the press published" (uncertainAt (runOutcome lost) == Just (publication [0x09] Nothing) && lostPublished == [0x09])

  fullRefused <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x08 } KeyShutter defaultHold
  fullRefusedPublished <- published fullRefused
  check "an S2 press the pool refuses stops with S1 published and no release sent"
    (uncertainAt (runOutcome fullRefused) == Just (publication [0x07] Nothing) && fullRefusedPublished == [0x07])

  stepRefused <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x2d } KeySubdialRight defaultHold
  check "a dial step the pool refuses stops with nothing published" (uncertainAt (runOutcome stepRefused) == Just nothingPublished)

  let faulting code = \(InputCode word) -> word == code
  pressReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x05 } KeyRight defaultHold
  pressReplyPublished <- published pressReply
  pressReplySlot <- ram pressReply callbackSlotAddress 4
  check "a failed reply after the press ran reports the press as possibly published, sends no release and restores the slot"
    (uncertainAt (runOutcome pressReply) == Just (publication [] (Just 0x05)) && pressReplyPublished == [0x05] && pressReplySlot == bytes (unWordValue callbackStockWord))

  releaseReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x87 } KeyHalfPress defaultHold
  releaseReplyPublished <- published releaseReply
  check "a failed reply after the release ran reports the release as possibly published"
    (uncertainAt (runOutcome releaseReply) == Just (publication [0x07] (Just 0x87)) && releaseReplyPublished == [0x07,0x87])

  s2Reply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x88 } KeyShutter defaultHold
  s2ReplyPublished <- published s2Reply
  check "a failed reply after the S2 release ran stops with S2 release possibly published and S1 release not sent"
    (uncertainAt (runOutcome s2Reply) == Just (publication [0x07,0x08] (Just 0x88)) && s2ReplyPublished == [0x07,0x08,0x88])

  let parsed arguments = (\(key,ms,directory) -> (keyName key, holdMilliseconds ms, directory)) <$> keyPressArguments arguments
  check "a bare key takes the default hold" (parsed ["up"] == Just ("up", holdMilliseconds defaultHold, Nothing))
  check "hold and output directory are read" (parsed ["shutter","--hold-ms","1000","/out"] == Just ("shutter",1000,Just "/out"))
  check "a dial step takes an output directory" (parsed ["dial-up","/out"] == Just ("dial-up", holdMilliseconds defaultHold, Just "/out"))
  forM_ [["full-press"],["menu"],["s2"],["trash"],["0x01"],["dial-up","--hold-ms","100"],["subdial-left","--hold-ms","100","/out"],["up","--hold-ms","49"],["up","--hold-ms","1001"],["up","--hold-ms","0x64"],["up","--hold-ms"],["up","/a","/b"],["up","--verbose"]] $ \arguments ->
    check ("refuses "++unwords arguments) (parsed arguments == Nothing)
  removeDirectoryRecursive root
  putStrLn "key-press tests: ok"
  where
    bytes value = [fromIntegral (value `div` 256^shift) | shift <- [0..3::Int]]
