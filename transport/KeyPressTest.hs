-- press-key against the key-event camera: what reaches the camera's channel 1,
-- what the run leaves in camera RAM, and where it stops.
module Main (main) where

import Control.Monad (forM_, unless)
import Data.IORef
import qualified Data.Map.Strict as Map
import Data.Word (Word8, Word32, Word64)
import System.Directory (removeDirectoryRecursive)
import System.FilePath ((</>))
import FujiAF.KeyPress
import FujiAF.KeyPressCamera
import FujiAF.RamPush (Address(..), WordValue(..), callbackSlotAddress, callbackStockWord, queryOutputAddress)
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
pressOn root state key hold = do
  tick <- newIORef (1000000000 :: Word64)
  let clock = TimedClock (atomicModifyIORef' tick (\n -> (n+1000,n))) (\ms -> modifyIORef' tick (+ fromIntegral ms*1000000))
      directory = root </> "session"
  ensurePrivateDirectory directory
  camera <- newKeyEventCamera state (readIORef tick)
  outcome <- runKeyPress key hold clock (keyCameraApi camera) directory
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

refused :: KeyPressOutcome -> Bool
refused (KeyPressRefused _) = True
refused _ = False

holdOf :: Int -> HoldMs
holdOf = either error id . mkHold

main :: IO ()
main = do
  root <- scratchDirectory "fuji-af-key-press-XXXXXX"
  forM_ expectedCodes $ \(name,press,release) -> do
    key <- maybe (error ("no key named "++name)) pure (parseKey name)
    run <- pressOn root stockKeyCameraState key (holdOf 250)
    check (name++" completes") (runOutcome run == KeyPressed)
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

  startup <- pressOn root stockKeyCameraState { cameraNotificationSink = 0x0073ad44 } KeyMenuOk defaultHold
  writes <- readIORef (keyCameraWrites (runCamera startup))
  check "a camera still in startup is refused before any write" (refused (runOutcome startup) && writes == 0)

  router <- pressOn root stockKeyCameraState { cameraNotificationRouter = 0 } KeyMenuOk defaultHold
  routerWrites <- readIORef (keyCameraWrites (runCamera router))
  check "a replaced notification router is refused before any write" (refused (runOutcome router) && routerWrites == 0)

  peer <- pressOn root stockKeyCameraState { cameraIdentity = const 0x5003 } KeyUp defaultHold
  peerEntered <- entered peer
  check "a bootstrap whose identity has bit 12 set enters no key event and reports nothing published" (uncertainAt (runOutcome peer) == Just NothingPublished && null peerEntered)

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
  check "an unpublished press stops before the release and reports nothing published"
    (uncertainAt (runOutcome exhausted) == Just NothingPublished && exhaustedEntered == [0x03] && null exhaustedPublished)

  lost <- pressOn root stockKeyCameraState { cameraPublicationStatus = failing 0x89 } KeyDispBack defaultHold
  lostPublished <- published lost
  check "an unpublished release reports the press published" (uncertainAt (runOutcome lost) == Just PressPublished && lostPublished == [0x09])

  let faulting code = \(InputCode word) -> word == code
  pressReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x05 } KeyRight defaultHold
  pressReplyPublished <- published pressReply
  check "a failed reply after the press ran reports the press as possibly published and sends no release"
    (uncertainAt (runOutcome pressReply) == Just PressMayBePublished && pressReplyPublished == [0x05])

  releaseReply <- pressOn root stockKeyCameraState { cameraReplyFault = faulting 0x87 } KeyHalfPress defaultHold
  releaseReplyPublished <- published releaseReply
  check "a failed reply after the release ran reports the release as possibly published"
    (uncertainAt (runOutcome releaseReply) == Just ReleaseMayBePublished && releaseReplyPublished == [0x07,0x87])

  let parsed arguments = (\(key,ms,directory) -> (keyName key, holdMilliseconds ms, directory)) <$> keyPressArguments arguments
  check "a bare key takes the default hold" (parsed ["up"] == Just ("up", holdMilliseconds defaultHold, Nothing))
  check "hold and output directory are read" (parsed ["half-press","--hold-ms","1500","/out"] == Just ("half-press",1500,Just "/out"))
  forM_ [["full-press"],["menu"],["shutter"],["up","--hold-ms","49"],["up","--hold-ms","10001"],["up","--hold-ms","0x64"],["up","--hold-ms"],["up","/a","/b"],["up","--verbose"]] $ \arguments ->
    check ("refuses "++unwords arguments) (parsed arguments == Nothing)
  removeDirectoryRecursive root
  putStrLn "key-press tests: ok"
  where
    bytes value = [fromIntegral (value `div` 256^shift) | shift <- [0..3::Int]]
