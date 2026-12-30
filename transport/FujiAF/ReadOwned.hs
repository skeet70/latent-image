-- Read-only memory watch on a body that runs the owned firmware, over the vendor
-- control reads of replacement/usb: the identity, the areas the firmware lets a
-- computer read, the plan's windows for one or more passes, the identity again.
--
-- No interface is claimed and nothing is written to the camera. Stock's
-- 04cb:ff80 service has another release number and is not eligible here; the
-- owned firmware's devices are not eligible for the stock operations.
module FujiAF.ReadOwned
  ( OwnedApi (..), Listed (..), selectOwned
  , OwnedWatch, mkOwnedWatch, ownedWindows, ownedPacing, ownedRequestCount
  , Identity (..), decodeIdentity, Area (..), decodeAreas, inside
  , identityRead, areasRead, windowRead
  , OwnedReport (..), ownedResultLine, runReadOwned
  ) where

import Control.Exception
import Control.Monad (forM_, unless, when)
import Data.Bits ((.&.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.IORef
import Data.Word (Word8)
import System.FilePath ((</>))
import FujiAF.Transport
import FujiAF.Read (journalCapFor, sessionFixedTransfers, word32At)
import FujiAF.Probe (probeName)
import FujiAF.ReadRam (Pacing, pacingIntervalMs, pacingPasses, ramCaptureName, readRamDramRanges, readRamRequestCap)
import FujiAF.Routes (RouteWindow (..), validateWindowPlan)
import FujiAF.SHA256 (sha256)
import qualified FujiAF.Broker as P

data Listed = Listed { listedPath :: String, listedVendor :: Int, listedProduct :: Int, listedRelease :: Int }
  deriving (Eq, Show)

-- The path is empty for a device that is not the owned firmware's.
data OwnedApi = OwnedApi
  { ownedInit :: Int -> IO (), ownedList :: Int -> IO [Listed]
  , ownedOpen :: Listed -> Int -> IO ()
  , ownedRead :: P.Transfer -> Int -> IO (Int,[Word8])
  , ownedClose :: Int -> IO (), ownedExit :: Int -> IO ()
  }

selectOwned :: [Listed] -> Either String Listed
selectOwned devices
  | length devices > 64 = Left (refusalMessage (InventoryCapExceeded (length devices)))
  | otherwise = case filter eligible devices of
      [] -> Left "no connected device of the owned firmware (04cb:ff80 release 5a01 or 04cb:02b6 release 5a02)"
      [device] -> Right device
      several -> Left (show (length several)++" devices of the owned firmware; disconnect all but one")
  where
    eligible device = listedVendor device == 0x04cb
      && (listedProduct device,listedRelease device) `elem` [(0xff80,0x5a01),(0x02b6,0x5a02)]

data OwnedWatch = OwnedWatch { ownedWindows :: [RouteWindow], ownedPacing :: Pacing }
  deriving (Eq, Show)

mkOwnedWatch :: [RouteWindow] -> Pacing -> Either String OwnedWatch
mkOwnedWatch windows pacing = do
  validateWindowPlan ownedReadCeilingBytes windows
  forM_ windows $ \window ->
    let start = routeWindowAddress window
        end = start + routeWindowBytes window
    in unless (any (\(low,high) -> low <= start && end <= high) readRamDramRanges)
         (Left ("read-owned window 0x"++probeName start++" is outside DRAM"))
  let requests = length windows * pacingPasses pacing
  unless (requests <= readRamRequestCap)
    (Left ("plan windows times passes is "++show requests++" reads, above the cap of "++show readRamRequestCap))
  pure (OwnedWatch windows pacing)

ownedRequestCount :: OwnedWatch -> Int
ownedRequestCount watch = length (ownedWindows watch) * pacingPasses (ownedPacing watch)

identityBytes, areaBytes :: Int
identityBytes = 32
areaBytes = 8

identityRead, areasRead :: P.Transfer
identityRead = P.ControlRead 0x49 0 0 identityBytes
areasRead = P.ControlRead 0x54 0 0 ownedReadCeilingBytes

windowRead :: RouteWindow -> P.Transfer
windowRead window = P.ControlRead 0x4d (address .&. 0xffff) (address `shiftR` 16) (routeWindowBytes window)
  where address = routeWindowAddress window

data Identity = Identity
  { identityBuild :: Int, identityLongest :: Int
  , identityAnswered :: Int, identityRefused :: Int, identityAborted :: Int
  } deriving (Eq, Show)

decodeIdentity :: [Word8] -> Either String Identity
decodeIdentity bytes
  | length bytes /= identityBytes = Left ("the identity has "++show (length bytes)++" bytes, not "++show identityBytes)
  | B.pack (take 8 bytes) /= C.pack "XM1READ1" = Left "the identity does not begin with XM1READ1"
  | any (/= 0) (drop 28 bytes) = Left "the identity's last word is not zero"
  | otherwise = Right (Identity (word32At 8 bytes) (word32At 12 bytes) (word32At 16 bytes) (word32At 20 bytes) (word32At 24 bytes))

-- Physical, the end not included.
data Area = Area { areaStart :: Int, areaEnd :: Int } deriving (Eq, Show)

decodeAreas :: [Word8] -> Either String [Area]
decodeAreas bytes
  | null bytes || length bytes `mod` areaBytes /= 0 = Left ("the area list has "++show (length bytes)++" bytes")
  | not (ordered 0 areas) = Left "the area list is not in order"
  | otherwise = Right areas
  where
    areas = [Area (word32At at bytes) (word32At (at+4) bytes) | at <- [0,areaBytes .. length bytes - areaBytes]]
    ordered above (Area start end:rest) = start >= above && start < end && ordered end rest
    ordered _ [] = True

-- Memory answers at 0x40000000 past the cache.
inside :: [Area] -> RouteWindow -> Bool
inside areas window = any (\(Area low high) -> low <= start && start + routeWindowBytes window <= high) areas
  where start = routeWindowAddress window .&. 0x3fffffff

data OwnedReport = OwnedReport { reportBuild :: Int, reportReads :: Int, reportPasses :: Int }
  deriving (Eq, Show)

ownedResultLine :: OwnedReport -> String
ownedResultLine report = "read-owned: build=0x"++probeName (reportBuild report)++";"++show (reportReads report)
  ++" reads;passes="++show (reportPasses report)++";nothing written"

-- The windows, the identity twice and the areas.
transferCount :: OwnedWatch -> Int
transferCount watch = ownedRequestCount watch + 3

journalCap :: OwnedWatch -> Int
journalCap = journalCapFor . transferCount

aggregateDeadline :: OwnedWatch -> Int
aggregateDeadline watch = transferTimeoutMs*(sessionFixedTransfers + transferCount watch)
  + pacingIntervalMs pacing*(pacingPasses pacing - 1)
  where pacing = ownedPacing watch

runReadOwned :: OwnedWatch -> Clock -> OwnedApi -> FilePath -> IO OwnedReport
runReadOwned watch clock api dir = runReadOwnedCore watch clock api dir `catch` \(e::SomeException) -> do
  _ <- try (recordWithin (journalCap watch) dir "session-uncertain" (take 4096 (displayException e))) :: IO (Either SomeException ())
  throwIO e

runReadOwnedCore :: OwnedWatch -> Clock -> OwnedApi -> FilePath -> IO OwnedReport
runReadOwnedCore watch clock api dir = do
  let windows = ownedWindows watch
      passes = pacingPasses (ownedPacing watch)
      intervalMs = pacingIntervalMs (ownedPacing watch)
      captured = dir </> "ram"
  s <- newSession clock (readsOnly api) dir (journalCap watch) (aggregateDeadline watch)
  held <- newHeld
  note s "prepared" ("read-owned;windows="++show (length windows)++";passes="++show passes
                     ++";interval-ms="++show intervalMs++";reads="++show (ownedRequestCount watch)++";writes=none")
  ensurePrivateDirectory captured
  mask $ \restore -> do
    result <- try $ restore $ do
      writeIORef (heldContext held) True
      bounded s "init" (ownedInit api)
      device <- bounded s "list" (ownedList api) >>= either P.reject pure . selectOwned
      note s "device" (show device)
      writeIORef (heldHandle held) True
      bounded s "open" (ownedOpen api device)
      let stop label bytes reason = do
            note s "read-owned-stop" (label++";reply="++P.hexBytes (take transferCeilingBytes bytes)++";"++reason)
            P.reject reason
          identify label = do
            bytes <- readOwned s identityRead
            identity <- either (stop label bytes) pure (decodeIdentity bytes)
            note s label (show identity)
            pure identity
      before <- identify "identity"
      areaList <- readOwned s areasRead
      writePrivateBytes (dir </> "areas.bin") (B.pack areaList)
      areas <- either (stop "areas" areaList) pure (decodeAreas areaList)
      note s "areas" (unwords ["0x"++probeName low++"..0x"++probeName high | Area low high <- areas])
      forM_ windows $ \window -> do
        let name = "window 0x"++probeName (routeWindowAddress window)
        unless (routeWindowBytes window <= identityLongest before)
          (stop "plan" [] (name++" is longer than the camera's longest read of "++show (identityLongest before)++" bytes; no memory read sent"))
        unless (inside areas window) (stop "plan" [] (name++" is in none of the camera's areas; no memory read sent"))
      forM_ [0 .. passes-1] $ \pass -> do
        when (pass > 0) (pauseMs clock intervalMs)
        tick <- nowNS clock
        note s "pass-start" ("pass="++show pass++";clock-ns="++show tick)
        forM_ windows $ \window -> do
          let address = routeWindowAddress window
              label = ramCaptureName pass address
          bytes <- readOwned s (windowRead window)
          unless (length bytes == routeWindowBytes window)
            (stop label bytes ("window "++label++" came with "++show (length bytes)++" of "++show (routeWindowBytes window)++" bytes"))
          let payload = B.pack bytes
          writePrivateBytes (captured </> (label++".bin")) payload
          note s "ram-read" ("pass="++show pass
            ++";index="++show (routeWindowIndex window)
            ++";address=0x"++probeName address
            ++";length="++show (routeWindowBytes window)
            ++";purpose="++routeWindowPurpose window
            ++";sha256="++sha256 payload)
      after <- identify "identity-after"
      -- An identity read counts itself.
      let expected = before { identityAnswered = (identityAnswered before + ownedRequestCount watch + 1) .&. 0xffffffff }
      unless (after == expected)
        (stop "identity-after" [] "the camera counts other reads than this session's: it started anew or another program read; the windows may be of two runs")
      pure (OwnedReport (identityBuild before) (ownedRequestCount watch) passes)
    errors <- newIORef ([] :: [String])
    let attempt label action = bounded s label action `catch` \(e::SomeException) -> modifyIORef' errors (++[label++": "++displayException e])
    readIORef (heldHandle held) >>= \yes -> when yes (attempt "close" (ownedClose api))
    readIORef (heldContext held) >>= \yes -> when yes (attempt "exit" (ownedExit api))
    failures <- readIORef errors
    case (result,failures) of
      (_, _:_) -> P.reject ("cleanup uncertain: "++show failures++either (\(e::SomeException) -> " after "++displayException e) (const "") result)
      (Left (e::SomeException),[]) -> throwIO e
      (Right report,[]) -> do
        note s "read-owned-complete" (ownedResultLine report)
        pure report

-- The session's transfers go through this; its device stages are the owned ones.
readsOnly :: OwnedApi -> UsbApi
readsOnly api = UsbApi
  { usbInit = \_ -> refused, usbList = \_ -> refused, usbOpen = \_ _ -> refused, usbClaim = \_ _ -> refused
  , usbTransfer = ownedRead api
  , usbRelease = \_ _ -> refused, usbClose = \_ -> refused, usbExit = \_ -> refused }
  where
    refused :: IO a
    refused = P.reject "stock device stage in an owned-firmware session"

-- A reply shorter than asked for is the caller's to judge.
readOwned :: Session -> P.Transfer -> IO [Word8]
readOwned s packet = do
  providerAvailable s
  note s "outgoing-before-dispatch" (show packet)
  (count,bytes) <- stageWithin transferTimeoutMs s ("dispatch "++show packet) (dispatchTransfer s packet)
  unless (length bytes == count) (P.reject "read count/bytes mismatch")
  pure bytes
