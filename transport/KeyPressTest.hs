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

-- | The scanner codes of reports/input-map-150.md section 4.
expectedCodes :: [(String, Word32, Word32)]
expectedCodes =
  [ ("menu-ok",0x01,0x81), ("up",0x02,0x82), ("down",0x03,0x83), ("left",0x04,0x84)
  , ("right",0x05,0x85), ("disp-back",0x09,0x89), ("half-press",0x07,0x87) ]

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
        when vanished (throwIO (ProviderFailure (-4) 0 []))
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
        when ("BulkIn" `isPrefixOf` show transfer && count == 2) (writeIORef replied True)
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

boundNs :: Word64
boundNs = fromIntegral pressToReleaseBoundMs * 1000000

holdOf :: Int -> HoldMs
holdOf = either error id . mkHold

main :: IO ()
main = do
  root <- scratchDirectory "fuji-af-key-press-XXXXXX"
  forM_ expectedCodes $ \(name,press,release) -> do
    key <- maybe (error ("no key named "++name)) pure (parseKey name)
    run <- pressOn root stockKeyCameraState key (holdOf 250)
    check (name++" completes with the press-to-release interval it observed") (completedWithin 250000 260000 (runOutcome run))
    codes <- published run
    check (name++" publishes its press then its release") (codes == [press,release])
    times <- map snd <$> readIORef (keyCameraPublished (runCamera run))
    check (name++" holds the press for the requested time") (case times of [a,b] -> b - a >= 250000000; _ -> False)
    effects <- readIORef (keyCameraSideEffects (runCamera run))
    check (name++" takes no other key_release_event branch") (null effects)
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

  forM_ [30000000, 120000000, 130000000, 180000000, 350000000] $ \cost -> do
    run <- pressWithTransferCost root cost stockKeyCameraState KeyMenuOk (holdOf 1000)
    times <- map snd <$> readIORef (keyCameraPublished (runCamera run))
    let label = show (cost `div` 1000000)++" ms per transfer"
        succeeded = case runOutcome run of
          KeyPressed interval -> intervalMicroseconds interval * 1000 < boundNs
          _ -> False
    check ("at "++label++" a completed run reports an interval inside the bound")
      (succeeded || not (completedWithin 0 maxBound (runOutcome run)))
    check ("at "++label++" no release reaches channel 1 the bound or more after the press")
      (case times of [a,b] -> b - a < boundNs; _ -> True)

  late <- pressWithTransferCost root 130000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  latePublished <- published late
  check "a release sent inside the bound whose reply ends after it is a stop with the release possibly published"
    (uncertainAt (runOutcome late) == Just ReleaseMayBePublished && latePublished == [0x01,0x81])

  unreleased <- pressWithTransferCost root 180000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  unreleasedPublished <- published unreleased
  check "a confirmed press whose release cannot be sent inside the bound stops with the press published and no release"
    (uncertainAt (runOutcome unreleased) == Just PressPublished && unreleasedPublished == [0x01])

  stalled <- pressWithTransferCost root 350000000 stockKeyCameraState KeyMenuOk (holdOf 1000)
  stalledPublished <- published stalled
  check "at 350 ms per transfer the run stops at the bound before the press is read, with no release sent"
    (uncertainAt (runOutcome stalled) == Just PressMayBePublished && stalledPublished == [0x01])

  journaled <- pressWithSlowJournal root boundNs KeyMenuOk defaultHold
  journaledPublished <- published journaled
  check "a release reply whose journal write carries the interval past the bound is a stop with the release possibly published"
    (uncertainAt (runOutcome journaled) == Just ReleaseMayBePublished && journaledPublished == [0x01,0x81])

  dropped <- pressWith root 0 True stockKeyCameraState KeyUp defaultHold
  droppedPublished <- published dropped
  droppedSlot <- ram dropped callbackSlotAddress 4
  check "a device lost during the hold stops with the release possibly published, warns to power off, and leaves the retargeted slot unrestored"
    (uncertainWith ReleaseMayBePublished "power it off now" (runOutcome dropped) && droppedPublished == [0x02]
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
    (uncertainAt (runOutcome unretargeted) == Just NothingPublished && null unretargetedEntered && unretargetedSlot == bytes (unWordValue callbackStockWord))

  peer <- pressOn root stockKeyCameraState { cameraIdentity = const 0x5003 } KeyUp defaultHold
  peerEntered <- entered peer
  check "a press bootstrap whose identity has bit 12 set reports nothing published and sends no release"
    (uncertainAt (runOutcome peer) == Just NothingPublished && null peerEntered)

  let identityFor code other = \(InputCode word) -> if word == code then other else 0x4003
  oddPress <- pressOn root stockKeyCameraState { cameraIdentity = const 0x4002 } KeyLeft defaultHold
  oddPressPublished <- published oddPress
  check "an unrecognized bit-12-clear identity on the press reports the press as possibly published and sends no release"
    (uncertainAt (runOutcome oddPress) == Just PressMayBePublished && oddPressPublished == [0x04])

  oddRelease <- pressOn root stockKeyCameraState { cameraIdentity = identityFor 0x81 0x4002 } KeyMenuOk defaultHold
  oddReleasePublished <- published oddRelease
  check "an unrecognized bit-12-clear identity on the release reports the release as possibly published"
    (uncertainAt (runOutcome oddRelease) == Just ReleaseMayBePublished && oddReleasePublished == [0x01,0x81])

  let failing code = \(InputCode word) -> if word == code then 0xffffffc2 else 0
  exhausted <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x03 } KeyDown defaultHold
  exhaustedEntered <- entered exhausted
  exhaustedPublished <- published exhausted
  check "a press the pool refuses stops before the release and reports nothing published"
    (uncertainAt (runOutcome exhausted) == Just NothingPublished && exhaustedEntered == [0x03] && null exhaustedPublished)

  lost <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x89 } KeyDispBack defaultHold
  lostPublished <- published lost
  check "a release the pool refuses reports the press published" (uncertainAt (runOutcome lost) == Just PressPublished && lostPublished == [0x09])

  let faulting code = \(InputCode word) -> word == code
  pressReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x05 } KeyRight defaultHold
  pressReplyPublished <- published pressReply
  pressReplySlot <- ram pressReply callbackSlotAddress 4
  check "a failed reply after the press ran reports the press as possibly published, sends no release and restores the slot"
    (uncertainAt (runOutcome pressReply) == Just PressMayBePublished && pressReplyPublished == [0x05] && pressReplySlot == bytes (unWordValue callbackStockWord))

  releaseReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x87 } KeyHalfPress defaultHold
  releaseReplyPublished <- published releaseReply
  check "a failed reply after the release ran reports the release as possibly published"
    (uncertainAt (runOutcome releaseReply) == Just ReleaseMayBePublished && releaseReplyPublished == [0x07,0x87])

  let parsed arguments = (\(key,ms,directory) -> (keyName key, holdMilliseconds ms, directory)) <$> keyPressArguments arguments
  check "a bare key takes the default hold" (parsed ["up"] == Just ("up", holdMilliseconds defaultHold, Nothing))
  check "hold and output directory are read" (parsed ["half-press","--hold-ms","1000","/out"] == Just ("half-press",1000,Just "/out"))
  forM_ [["full-press"],["menu"],["shutter"],["up","--hold-ms","49"],["up","--hold-ms","1001"],["up","--hold-ms","0x64"],["up","--hold-ms"],["up","/a","/b"],["up","--verbose"]] $ \arguments ->
    check ("refuses "++unwords arguments) (parsed arguments == Nothing)
  removeDirectoryRecursive root
  putStrLn "key-press tests: ok"
  where
    bytes value = [fromIntegral (value `div` 256^shift) | shift <- [0..3::Int]]
