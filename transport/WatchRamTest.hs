module Main where

import Control.Exception
import Control.Monad (forM_, unless, when)
import Data.IORef
import Data.List (isInfixOf)
import Data.Word (Word8, Word64)
import System.Directory
import System.FilePath
import System.IO (readFile')
import FujiAF.Routes (RouteWindow(..))
import FujiAF.TestScratch (scratchDirectory)
import FujiAF.Transport
import FujiAF.WatchRam
import qualified FujiAF.Broker as P

check :: String -> Bool -> IO ()
check label yes = unless yes (error label)

le32 :: Int -> [Word8]
le32 value = [fromIntegral ((value `div` 256^index) `mod` 256) | index <- [0..3::Int]]

u32 :: Int -> [Word8] -> Int
u32 at bytes = sum [fromIntegral byte * 256^index | (index,byte) <- zip [0..3::Int] (take 4 (drop at bytes))]

stateWord, switchWord :: Int
stateWord = 0x009500ec
switchWord = 0x008280b8

switchWindows :: [RouteWindow]
switchWindows = [RouteWindow 0 stateWord 4 "screen state", RouteWindow 1 switchWord 4 "power chip register 0x60"]

-- A camera whose words depend on its time. The transfer that starts at or
-- after `gone` fails, and so does every later one; one at or after `stuck`
-- never comes back. Replies at or after `garbled` have a wrong echo. The PC's
-- clock fails at `broken`; Ctrl-C comes in the transfer at `interrupted`.
data Body = Body { gate :: Word8, word :: Int -> Word64 -> Int, gone :: Word64, garbled :: Word64, stuck :: Word64, broken :: Word64, interrupted :: Word64 }

stock :: Body
stock = Body 1 (\_ _ -> 0) maxBound maxBound maxBound maxBound maxBound

data Run = Run { outcome :: Either SomeException WatchResult, sent :: [P.Transfer], released :: Int, cues :: [Int] }

ms :: Word64 -> Word64
ms = (*1000000)

run :: Body -> Int -> FilePath -> IO Run
run body seconds dir = do
  createDirectory dir
  now <- newIORef 0
  asked <- newIORef []
  packets <- newIORef []
  cleanup <- newIORef 0
  cue <- newIORef []
  let device = Candidate "001:2.3" 0x04cb 0xff80 (Descriptors 1 0 0 255 0 0 0x81 2 512 512 0 1 [])
      announced bytes = do
        outgoing <- readFile' (dir </> "outgoing.v1")
        check "a frame was sent before it was on disk" (P.hexBytes bytes `isInfixOf` outgoing)
      reply size = do
        request <- readIORef asked
        time <- readIORef now
        pure $ case size of
          8 -> [0x61,0x2b,0,0,0,0,1,0]
          2 -> [0x61,0x2b]
          128 -> [0,0,0x15,0] ++ replicate 12 0 ++ concat [[fromIntegral (fromEnum c),0] | c <- "X-M1"] ++ replicate 104 0
          292 -> concatMap le32 [0x1a0002,0,0,0,2,1,0,0,256] ++ replicate 0xf7 0 ++ [gate body] ++ replicate 8 0
          _ -> let address = u32 0x1c request
                   echoed = if time >= garbled body then address+4 else address
               in concatMap le32 [0x200001,0,0,0,2,0,0,echoed,u32 0x20 request] ++ le32 (word body address time)
      transfer packet _ = do
        time <- readIORef now
        when (time >= gone body) (throwIO (ProviderFailure (-4) 0 [] ""))
        when (time >= stuck body) (throwIO (ProviderUnreturned 6000))
        writeIORef now (time + ms 2)
        when (time == interrupted body) (throwIO UserInterrupt)
        modifyIORef' packets (++[packet])
        case packet of
          P.ControlWrite _ _ _ _ bytes -> announced bytes >> pure (length bytes,[])
          P.BulkOut _ bytes -> announced bytes >> writeIORef asked bytes >> pure (length bytes,[])
          P.BulkIn _ size -> (,) size <$> reply size
          P.ControlRead {} -> P.reject "control read in a stock session"
      api = UsbApi (\_ -> pure ()) (\_ -> pure [device]) (\_ _ -> pure ()) (\_ _ -> pure ()) transfer
        (\_ _ -> modifyIORef' cleanup (+1)) (\_ -> modifyIORef' cleanup (+1)) (\_ -> modifyIORef' cleanup (+1))
      watch = either error id (mkWordWatch switchWindows seconds)
  result <- try (runWatchRam watch (length <$> readIORef packets >>= \count -> modifyIORef' cue (++[count])) (Clock (readIORef now >>= \time -> if time >= broken body then ioError (userError "the PC's clock failed") else pure time)) api dir)
  Run result <$> readIORef packets <*> readIORef cleanup <*> readIORef cue

type Round = (Int,Int,Word64,[(String,Word64,String)])

roundsOf :: FilePath -> IO [Round]
roundsOf dir = map read . lines <$> readFile' (dir </> roundsFile)

ramFrames :: [P.Transfer] -> [[Word8]]
ramFrames packets = [frame | P.BulkOut _ frame <- packets, take 4 frame == [1,0,0x20,0]]

rejects :: String -> String -> Run -> IO ()
rejects label fragment result = do
  check (label++": "++either displayException show (outcome result))
    (either ((fragment `isInfixOf`) . displayException) (const False) (outcome result))
  check (label++": every host resource is released once") (released result == 3)

main :: IO ()
main = do
  root <- scratchDirectory "fuji-af-watch-ram-XXXXXX"
  flip finally (removeDirectoryRecursive root) $ do
    forM_ [ (switchWindows,0), (switchWindows,121), ([],5), ([RouteWindow 0 stateWord 17 "long"],5), ([RouteWindow 0 0xfff50000 4 "mmio"],5)
          , ([RouteWindow index (stateWord+4*index) 4 "many" | index <- [0..4]],5) ] $ \(windows,seconds) ->
      check ("refused: "++show (windows,seconds)) (either (const True) (const False) (mkWordWatch windows seconds))
    check "arguments" (watchRamArguments ["/p.json","--seconds","20","/out"] == Just ("/p.json",20,Just "/out"))
    forM_ [ [], ["/p.json"], ["/p.json","--seconds"], ["/p.json","--seconds","-3"], ["/p.json","--seconds","3","/a","/b"], ["--seconds","3","/p.json"] ] $ \tokens ->
      check ("arguments refused: "++show tokens) (watchRamArguments tokens == Nothing)

    -- The switch turns at 300 ms, the state follows at 480 ms and the supply goes at 620 ms.
    let off = root </> "off"
        turned address time | address == switchWord = if time >= ms 300 then 1 else 0
                            | otherwise = if time >= ms 480 then 0xd else 1
    switched <- run stock { word = turned, gone = ms 620 } 20 off
    rounds <- roundsOf off
    let values = [[value | (_,_,value) <- samples] | (_,_,_,samples) <- rounds]
    check ("a failed read ends the watch without an error: "++either displayException show (outcome switched))
      (case outcome switched of
        Right (WatchResult count (ReadFailed _) failures) -> count > 20 && length rounds - count `elem` [0,1] && not (null failures)
        _ -> False)
    check "the switch is seen before the state" (["01000000","01000000"] `elem` values && last (filter ((== 2) . length) values) == ["0d000000","01000000"])
    check "each round reads the state first" (all (\(_,_,_,samples) -> take 1 [address | (address,_,_) <- samples] == ["0x009500ec"]) rounds)
    check "a round takes its eight transfers and nothing else"
      (and [later - earlier == ms 16 | ((_,_,earlier,_),(_,_,later,_)) <- zip rounds (drop 1 rounds)])
    check "every host resource is released once after the failed read" (released switched == 3)
    check "the cue comes once, after the first round" (cues switched == [18])

    -- The second word's transfer fails, so the last line has the first word alone.
    let part = root </> "part"
    cut <- run stock { gone = ms 46 } 20 part
    partial <- roundsOf part
    check ("a round cut in the middle keeps the word it has: "++show partial)
      ([length samples | (_,_,_,samples) <- partial] == [2,1] && either (const False) ((== 1) . watchRounds) (outcome cut))

    early <- run stock { gone = ms 24 } 20 (root </> "early")
    rejects "a camera gone in the first round" "native transfer status -4" early
    check "no cue without a complete round" (null (cues early))

    hung <- run stock { stuck = ms 46 } 20 (root </> "hung")
    check ("a transfer that never comes back is its own end: "++either displayException show (outcome hung))
      (case outcome hung of
        Right result@(WatchResult 1 (CallOutstanding _) _) -> "call outstanding, cut the supply" `isInfixOf` watchRamResultLine result
        _ -> False)
    check "nothing enters the provider after it" (released hung == 0)

    let refused = root </> "refused"
    denied <- run stock { garbled = ms 46 } 20 refused
    rejects "a wrong reply in the middle of a round" "echoed address/length" denied
    kept <- roundsOf refused
    check ("the round keeps the word before the wrong reply: "++show kept) ([length samples | (_,_,_,samples) <- kept] == [2,1])

    faulty <- run stock { broken = ms 46 } 20 (root </> "faulty")
    check ("a fault of the PC is no failed read: "++either displayException show (outcome faulty))
      (either (("the PC's clock failed" `isInfixOf`) . displayException) (const False) (outcome faulty))

    stopped <- run stock { interrupted = ms 46 } 20 (root </> "stopped")
    rejects "Ctrl-C in a transfer" "user interrupt" stopped

    let long = root </> "long"
    timed <- run stock 1 long
    steady <- roundsOf long
    check ("the time ends the watch: "++either displayException show (outcome timed))
      (either (const False) (\result -> watchEnd result == TimeUp && null (watchCleanup result) && watchRounds result == length steady) (outcome timed))
    check "the session's time is the plan's" (let (_,_,started,_) = last steady in started < ms 1040 && started > ms 1000)
    check "only the plan's two reads are sent" (all (\frame -> u32 0x10 frame == 2 && u32 0x1c frame `elem` [stateWord,switchWord]) (ramFrames (sent timed)))
    check "the session is closed once" (length [() | P.ControlWrite _ _ _ _ (0xc4:_) <- sent timed] == 1)

    shut <- run stock { gate = 0 } 5 (root </> "gate")
    rejects "a closed gate" "0xf7 reads 0x00" shut
    check "a closed gate sends no RAM read" (null (ramFrames (sent shut)))
    wrong <- run stock { garbled = ms 100 } 5 (root </> "garbled")
    rejects "a reply for another address" "echoed address/length" wrong
  putStrLn "watch-ram: plan limits, end by a failed read, cut round, end by time, order, frames on disk, gate and wrong reply passed"
