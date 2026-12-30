-- read-owned through ownedApiWith against an in-process body with the owned
-- firmware. No USB device is listed or opened.
module Main (main) where

import Control.Exception (SomeException, displayException, finally, try)
import Control.Concurrent (threadDelay)
import Control.Monad (forM_, unless)
import Data.Bits (shiftR, (.&.))
import qualified Data.ByteString as B
import Data.IORef
import Data.List (isInfixOf)
import Data.Word (Word8)
import Foreign.C (newCString, peekCString)
import Foreign.C.Types (CInt)
import Foreign.Marshal.Array (pokeArray)
import Foreign.Storable (poke)
import System.Directory
import System.FilePath ((</>))
import FujiAF.Native (NativeCalls (..), OwnedCalls (..), ownedApiWith)
import FujiAF.ReadOwned
import FujiAF.ReadRam (Pacing, mkPacing, singlePass)
import FujiAF.Routes (RouteWindow (..))
import FujiAF.TestScratch (scratchDirectory)
import FujiAF.Transport
import qualified FujiAF.Broker as P

check :: String -> Bool -> IO ()
check label yes = unless yes (error label)

-- (vendor, product, release)
type Ids = (Int,Int,Int)

readbackBody, copyBody, stockBody :: Ids
readbackBody = (0x04cb,0xff80,0x5a01)
copyBody = (0x04cb,0x02b6,0x5a02)
stockBody = (0x04cb,0xff80,0x0100)

data Body = Body
  { bodyDevices :: [Ids]
  , bodyMark :: String
  , bodyAreas :: [Word8]
  , bodyLongest :: Int
  , bodyEnding :: Int -> Ending  -- of the n-th memory read
  , bodyLast :: [Int] -> [Int]   -- what changes the last identity's words
  , bodyIdentity :: [Word8] -> [Word8]
  , bodyPauseMs :: Int           -- how long the clock says a pause of 1 ms took
  }

data Ending = Whole | Short Int | Failing CInt

body :: Body
body = Body [readbackBody] "XM1READ1" (areaList [(0x1000,0x9000),(0x100000,0x200000)]) 4096 (const Whole) id id 1

areaList :: [(Int,Int)] -> [Word8]
areaList areas = concat [le32 low ++ le32 high | (low,high) <- areas]

type Request = (Word8,Int,Int,Int)

data Run = Run { outcome :: Either String OwnedReport, requests :: [Request], calls :: [String], pauses :: [Int], directory :: FilePath }

le32 :: Int -> [Word8]
le32 value = [fromIntegral (value `shiftR` shift .&. 0xff) | shift <- [0,8,16,24]]

memoryAt :: Int -> Word8
memoryAt address = fromIntegral ((address * 7 + address `shiftR` 9) .&. 0xff)

run :: FilePath -> String -> Body -> OwnedWatch -> IO Run
run root name device watch = do
  let out = root </> name
  ensurePrivateDirectory out
  sent <- newIORef []
  called <- newIORef []
  answered <- newIORef (5::Int)
  paused <- newIORef []
  let call label = modifyIORef' called (++[label]) >> pure 0
      ids index slot = let (vendor,product',release) = bodyDevices device !! index in [vendor,product',release] !! slot
      read' request value index buffer size ms countPtr = do
        let request' = (request,fromIntegral value,fromIntegral index,fromIntegral size)
            asked = fromIntegral size :: Int
            address = fromIntegral index * 0x10000 + fromIntegral value :: Int
            give bytes = pokeArray buffer bytes >> poke countPtr (fromIntegral (length bytes)) >> pure 0
        earlier <- length . filter (\(kind,_,_,_) -> kind == 0x4d) <$> readIORef sent
        identities <- length . filter (\(kind,_,_,_) -> kind == 0x49) <$> readIORef sent
        modifyIORef' sent (++[request'])
        check (name++": the read has a time limit") (ms >= 1 && ms <= 5000)
        outgoing <- readFile (out </> "outgoing.v1")
        check (name++": "++show request'++" is durable before it goes out")
          (show (P.ControlRead (fromIntegral request) (fromIntegral value) (fromIntegral index) asked) `isInfixOf` last (lines outgoing))
        case request of
          0x49 -> do
            modifyIORef' answered (+1)
            count <- readIORef answered
            let counts = (if identities > 0 then bodyLast device else id) [0xabcd1234,bodyLongest device,count,3,1,0]
            give (take asked (bodyIdentity device (map (fromIntegral . fromEnum) (bodyMark device) ++ concatMap le32 counts)))
          0x54 -> give (bodyAreas device)
          _ -> do
            modifyIORef' answered (+1)
            let bytes = [memoryAt (at .&. 0x3fffffff) | at <- [address .. address+asked-1]]
            case bodyEnding device earlier of
              Whole -> give bytes
              Short count -> give (take count bytes)
              Failing status -> pure status
      unused what = fail (what++" is for stock's service")
      native = NativeCalls
        { callLoad = pure 0, callInit = pure 0, callList = unused "the stock listing"
        , callPath = \index -> newCString ("001:"++show index), callField = \index slot -> pure (fromIntegral (ids (fromIntegral index) (fromIntegral slot)))
        , callOpen = \path -> peekCString path >>= \listed -> call ("open "++listed), callClaim = unused "the claim", callTransfer = \_ _ _ _ _ _ -> unused "the transfer"
        , callRelease = unused "the release", callClose = call "close", callExit = call "exit", callTrace = \_ _ -> pure 0 }
      api = ownedApiWith native (OwnedCalls (pure (fromIntegral (length (bodyDevices device)))) read')
      clock = TimedClock ((\now ms -> now + 1000000 * fromIntegral (bodyPauseMs device * sum ms)) <$> nowNS realClock <*> readIORef paused)
                         (\ms -> modifyIORef' paused (++[ms]))
  result <- try (runReadOwned watch clock api out)
  Run (either (\e -> Left (displayException (e::SomeException))) Right result) <$> readIORef sent <*> readIORef called <*> readIORef paused <*> pure out

watchOf :: [(Int,Int)] -> Pacing -> OwnedWatch
watchOf windows = either error id . mkOwnedWatch [RouteWindow index address size "test" | (index,(address,size)) <- zip [0..] windows]

windows3 :: [(Int,Int)]
windows3 = [(0x1000,4096),(0x40108ffe,6),(0x1ffffc,4)]

identityRequest, areasRequest :: Request
identityRequest = (0x49,0,0,32)
areasRequest = (0x54,0,0,4096)

stopped :: String -> Run -> [Request] -> [String] -> IO ()
stopped fragment result sent called = do
  check (fragment++": stopped with "++show (outcome result)) (either (fragment `isInfixOf`) (const False) (outcome result))
  check (fragment++": requests "++show (requests result)) (requests result == sent)
  check (fragment++": calls "++show (calls result)) (calls result == called)
  journal <- readFile (directory result </> "journal.v1")
  check (fragment++": the journal says how the session ended") ("session-uncertain" `isInfixOf` journal)

main :: IO ()
main = do
  root <- scratchDirectory "read-owned"
  flip finally (removeDirectoryRecursive root) $ do
    let once = watchOf windows3 singlePass
        memory = [(0x4d,0x1000,0,4096),(0x4d,0x8ffe,0x4010,6),(0x4d,0xfffc,0x1f,4)]

    forM_ [("readback",readbackBody),("copy",copyBody)] $ \(name,ids) -> do
      let twice = watchOf windows3 (either error id (mkPacing 2 100))
      good <- run root name body { bodyDevices = [stockBody,(0x1d6b,2,0x612),ids] } twice
      check (name++": "++show (outcome good)) (outcome good == Right (OwnedReport 0xabcd1234 6 2))
      check (name++": requests "++show (requests good)) (requests good == [identityRequest,areasRequest] ++ memory ++ memory ++ [identityRequest])
      check (name++": calls "++show (calls good)) (calls good == ["open 001:2","close","exit"])
      check (name++": pauses "++show (pauses good)) (pauses good == [100])
      forM_ [("000-00001000",0x1000,4096),("000-40108ffe",0x108ffe,6),("001-001ffffc",0x1ffffc,4)] $ \(file,start,size) -> do
        bytes <- B.readFile (directory good </> "ram" </> (file++".bin"))
        check (name++": "++file) (B.unpack bytes == map memoryAt [start .. start+size-1])
      outgoing <- lines <$> readFile (directory good </> "outgoing.v1")
      check (name++": every request is in outgoing.v1") (length outgoing == length (requests good))

    none <- run root "stock" body { bodyDevices = [stockBody,(0x04cb,0x02b6,0x0100),(0x04cb,0xff80,0x5a02)] } once
    stopped "no connected device of the owned firmware" none [] ["exit"]
    two <- run root "two" body { bodyDevices = [readbackBody,copyBody] } once
    stopped "2 devices of the owned firmware" two [] ["exit"]

    mark <- run root "mark" body { bodyMark = "XM1READ2" } once
    stopped "XM1READ1" mark [identityRequest] ["open 001:0","close","exit"]
    forM_ [("gap",(0x8ffe,4)),("below",(0xffc,8)),("overlay",(0x40300000,4))] $ \(name,window) -> do
      outside <- run root name body (watchOf (windows3 ++ [window]) singlePass)
      stopped "none of the camera's areas" outside [identityRequest,areasRequest] ["open 001:0","close","exit"]
    long <- run root "long" body { bodyLongest = 2048 } once
    stopped "longer than the camera's longest read" long [identityRequest,areasRequest] ["open 001:0","close","exit"]
    forM_ [("disorder",areaList [(0x100000,0x200000),(0x1000,0x9000)]),("empty",[]),("reversed",areaList [(0x9000,0x1000)])
          ,("overlap",areaList [(0x1000,0x9000),(0x8000,0x200000)]),("uneven",take 12 (bodyAreas body))] $ \(name,areas) -> do
      bad <- run root name body { bodyAreas = areas } once
      stopped "area list" bad [identityRequest,areasRequest] ["open 001:0","close","exit"]

    let second ending index = if index == (1::Int) then ending else Whole
        untilSecond = [identityRequest,areasRequest] ++ take 2 memory
    refused <- run root "refused" body { bodyEnding = second (Failing (-9)) } once
    stopped "native transfer status -9" refused untilSecond ["open 001:0","close","exit"]
    kept <- doesFileExist (directory refused </> "ram" </> "000-00001000.bin")
    check "the window before a refusal is kept" kept
    short <- run root "short" body { bodyEnding = second (Short 5) } once
    stopped "5 of 6 bytes" short untilSecond ["open 001:0","close","exit"]
    pending <- run root "pending" body { bodyEnding = second (Failing (-118)) } once
    stopped "no further provider call" pending untilSecond ["open 001:0"]
    forM_ (zip [0..] [[1,0,0,0,0],[0,0,1,0,0],[0,0,-1,0,0],[0,0,0,1,0],[0,0,0,0,1]]) $ \(index,changes) -> do
      others <- run root ("others-"++show (index::Int)) body { bodyLast = zipWith (+) (changes ++ [0]) } once
      stopped "counts other reads" others ([identityRequest,areasRequest] ++ memory ++ [identityRequest]) ["open 001:0","close","exit"]
    forM_ [("identity-short",take 28),("identity-end",\bytes -> take 28 bytes ++ [0,0,0,1])] $ \(name,change) -> do
      wrong <- run root name body { bodyIdentity = change } once
      stopped "the identity" wrong [identityRequest] ["open 001:0","close","exit"]
    late <- run root "late" body { bodyPauseMs = 10000 } (watchOf windows3 (either error id (mkPacing 2 100)))
    stopped "deadline" late ([identityRequest,areasRequest] ++ memory) ["open 001:0"]

    let hanging = ownedApiWith (error "no other call") (OwnedCalls (pure 0) (\_ _ _ _ _ _ _ -> threadDelay 30000000 >> pure 0))
    returned <- try (ownedRead hanging identityRead 10)
    check "a read that does not return is given up" (either (\(ProviderUnreturned waited) -> waited == 1010) (const False) returned)

    let plan windows = either (const False) (const True) (mkOwnedWatch [RouteWindow index address size "test" | (index,(address,size)) <- zip [0..] windows] singlePass)
    check "a page is one read" (plan [(0x1fffffff - 4095,4096)])
    forM_ [[],[(0x1000,0)],[(0x1000,4097)],[(0x1ffffffc,8)],[(0x20000000,4)],[(0xfff54000,4)],[(0x80000000,4)],[(0x1000,4),(0x1000,8)]] $ \windows ->
      check ("refused plan "++show windows) (not (plan windows))
  putStrLn "read-owned: ok"
