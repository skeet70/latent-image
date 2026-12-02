{-# LANGUAGE OverloadedStrings #-}
module Main (main) where

import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, encode, object, (.=))
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (sortOn)
import Data.Word (Word8, Word32)
import FujiAF.ConsoleStore (word16le)
import FujiAF.ReadRam (mkRamWatch, ramCaptureName, readRamRequestLength, singlePass)
import FujiAF.Routes (RouteWindow(..))
import FujiAF.Transport (writePrivateBytes)
import System.Environment (getArgs)
import System.Exit (die)
import System.FilePath ((</>))
import Text.Printf (printf)
import Text.Read (readMaybe)

newtype Address = Address Int deriving (Eq, Ord, Show)
newtype Bytes = Bytes Int deriving (Eq, Show)
newtype TaskId = TaskId Word8 deriving (Eq, Show)
newtype Slot = Slot Int deriving (Eq, Ord, Show)
newtype Tick = Tick Word32 deriving (Eq, Ord, Show)
data Window = Window Address Bytes String
newtype Capture = Capture FilePath

offset :: Address -> Int -> Address
offset (Address address) n = Address (address + n)

window :: Int -> Int -> String -> Window
window a n = Window (Address a) (Bytes n)

word :: B.ByteString -> Int -> Word32
word b n = fromIntegral (word16le b n) .|. (fromIntegral (word16le b (n+2)) `shiftL` 16)

require :: Bool -> String -> IO ()
require ok = unless ok . die

writePlan :: FilePath -> [Window] -> IO ()
writePlan path windows = do
  let rows = zipWith (\i (Window (Address a) (Bytes n) p) -> RouteWindow i a n p) [0..] windows
  _ <- either die pure (mkRamWatch rows singlePass)
  writePrivateBytes path (L.toStrict (encode (object ["windows" .= map row rows]) <> "\n"))
  where
    row :: RouteWindow -> Value
    row (RouteWindow i a n p) = object ["index" .= i, "address" .= (printf "0x%08x" a :: String), "length" .= n, "purpose" .= p]

readWindow :: Capture -> Int -> Window -> IO B.ByteString
readWindow (Capture path) pass (Window (Address a) (Bytes n) _) = do
  let file = path </> "ram" </> ramCaptureName pass a ++ ".bin"
  bytes <- B.readFile file
  require (B.length bytes == n) ("wrong window length: " ++ file)
  pure bytes

cut :: Address -> Bytes -> Int -> String -> [Window]
cut base (Bytes n) quantum purpose =
  [Window (offset base i) (Bytes (min quantum (n-i))) purpose | i <- [0,quantum..n-1]]

heapWindows :: [Window]
heapWindows = [window 0x00829a08 4 "stock general heap current break", window 0x009adda8 4 "stock current arena bytes", window 0x009addd0 8 "stock maximum arena bytes and duplicate non-mmap total"]

data Heap = Heap { currentBacking :: Bytes, peakBacking :: Bytes } deriving (Eq, Show)

heap :: Word32 -> Word32 -> Word32 -> Word32 -> Either String Heap
heap brk arena peak total
  | brk < base || brk > base + capacity || brk-base /= arena = Left "inconsistent break/arena; sample could overlap an allocator operation"
  | arena == 0 || peak < arena || peak > capacity || peak /= total = Left "invalid stock heap peak or overlapping allocator operation"
  | otherwise = Right (Heap (Bytes (fromIntegral arena)) (Bytes (fromIntegral peak)))
  where
    base = 0x00a71a00
    capacity = 0x180000 - 0x20

readHeap :: Capture -> Int -> IO Heap
readHeap capture pass = do
  rows <- mapM (readWindow capture pass) heapWindows
  case rows of
    [brk, arena, maxima] -> either die pure (heap (word brk 0) (word arena 0) (word maxima 0) (word maxima 4))
    _ -> die "invalid heap layout"

heapReport :: Capture -> Int -> IO ()
heapReport capture passes = do
  observations <- mapM (readHeap capture) [0..passes-1]
  let Bytes n = foldr (\h (Bytes best) -> let Bytes peak = peakBacking h in Bytes (max peak best)) (Bytes 0) observations
  require (and (zipWith (<=) (map peakOf observations) (drop 1 (map peakOf observations)))) "stock peak decreased across passes"
  forM_ (zip [0::Int ..] observations) $ \(p, Heap (Bytes current) (Bytes maximumSeen)) ->
    printf "pass=%d backing_bytes=%d boot_max_backing_bytes=%d\n" p current maximumSeen
  printf "stock_remaining_at_peak_bytes=%d; this is backing margin, not allocatable payload or owned-bank margin\n" (0x180000 - 0x20 - n)
  where peakOf (Heap _ (Bytes x)) = x

heapTasks :: [TaskId]
heapTasks = map TaskId [1,2,3,4,7,33,35,36,43,55,56,62,64,72,73,80]

data Domain = A | B deriving (Eq, Show)
data Stack = Stack TaskId Domain Address Bytes deriving (Eq, Show)

taskRecord :: Domain -> TaskId -> Window
taskRecord domain (TaskId tid) = window (base + 40*(fromIntegral tid-1) + 0x10) 24 ("stock task creation record " ++ show domain ++ " " ++ show tid)
  where base = case domain of A -> 0x4005beac; B -> 0x400ebe6c

stackMap :: [Window]
stackMap = [taskRecord domain tid | tid <- heapTasks, domain <- [A,B]]

stackDescriptor :: TaskId -> Domain -> B.ByteString -> Either String (Maybe Stack)
stackDescriptor task@(TaskId tid) domain record
  | B.length record /= 24 = Left "truncated creation record"
  | active == 0 = Right Nothing
  | active /= 1 || word record 16 /= fromIntegral tid = Left "invalid creation record identity"
  | size < 4 || size > 0x4b000 || size `mod` 4 /= 0 || base `mod` 4 /= 0 = Left "invalid stack alignment or size"
  | base < 0x00a10200 || base + size > 0x00a5b200 = Left "stack outside stock task reservation pool"
  | otherwise = Right (Just (Stack task domain (Address base) (Bytes size)))
  where
    active = word record 20
    raw = fromIntegral (word record 4)
    base = if raw >= 0x40000000 then raw - 0x40000000 else raw
    size = fromIntegral (word record 0)

readStackMap :: Capture -> IO [Stack]
readStackMap capture = do
  stacks <- fmap concat $ forM heapTasks $ \task -> do
    records <- forM [A,B] $ \domain -> readWindow capture 0 (taskRecord domain task) >>= either die pure . stackDescriptor task domain
    case records of
      [Nothing, Nothing] -> putStrLn ("not-published " ++ show task) >> pure []
      [Just stack, Nothing] -> pure [stack]
      [Nothing, Just stack] -> pure [stack]
      _ -> die "task published in both stock scheduler domains"
  let ranges = sortOn fst [(base, base+size) | Stack _ _ (Address base) (Bytes size) <- stacks]
  require (not (null ranges) && and (zipWith (<=) (map snd ranges) (map fst (drop 1 ranges)))) "empty or overlapping stack map"
  pure stacks

stackWindows :: Stack -> [Window]
stackWindows (Stack task domain addr size) =
  let (Window a n purpose) = taskRecord domain task
  in taskRecord domain task : cut addr size readRamRequestLength ("stock painted stack " ++ show task) ++ [Window (offset a (-0x40000000)) n purpose]
stackReport :: [Stack] -> Capture -> IO ()
stackReport stacks capture = forM_ stacks $ \stack@(Stack (TaskId tid) domain _ (Bytes size)) -> do
  rows <- mapM (readWindow capture 0) (stackWindows stack)
  case rows of
    start:rest | end:body <- reverse rest -> do
      record <- either die pure (stackDescriptor (TaskId tid) domain start)
      require (start == end && record == Just stack) "stack descriptor changed; do not attribute this sample"
      let unchanged = sum (map B.length (takeWhile (B.all (==tid)) (reverse body)))
          partial = case dropWhile (B.all (==tid)) (reverse body) of
            prefix:_ -> B.length (B.takeWhile (==tid) prefix)
            [] -> 0
          painted = unchanged + partial
      printf "task=%d domain=%s arena_bytes=%d painted_prefix_bytes=%d touched_depth_lower_bound_bytes=%d\n" tid (show domain) size painted (size-painted)
    _ -> die "incomplete stack capture"

consoleBase, consoleTailHeader :: Int
consoleBase = 0x400a0800
consoleTailHeader = 0x000a0800

consoleLastSlot :: Window
consoleLastSlot = window 0x400c07e4 16 "last slot wrap witness"

consoleWindows :: [Window]
consoleWindows =
  [ window 0x400c0800 4 "stock console tick before cursor"
  , window consoleBase 32 "stock console header and next index"
  , window 0x000c0800 4 "stock console tick after cursor"
  , window 0x40a5b5e0 3 "stock trace mode enable threshold"
  , window 0x4004f25c 4 "stock console writer gate"
  , window 0x4089ea94 4 "stock send-hook pointer"
  , consoleLastSlot
  ]

data Console = Console Slot Tick Tick deriving (Eq, Show)

cursor :: B.ByteString -> Either String Slot
cursor b
  | word16le b 0x1c /= 8188 || raw >= 8187 = Left "invalid console capacity or cursor at wrap boundary"
  | otherwise = Right (Slot (fromIntegral raw))
  where raw = word16le b 0x1e

readConsole :: Capture -> IO Console
readConsole capture = do
  rows <- mapM (readWindow capture 0) consoleWindows
  case rows of
    [pre, header, post, mode, gate, hook, lastRecord] -> do
      require (mode == B.pack [0,1,1] && word gate 0 == 1 && word hook 0 == 0x00726478) "stock AF message tracing not admitted"
      position <- either die pure (cursor header)
      let before = Tick (word pre 0); after = Tick (word post 0)
      require (before <= after) "console ticks out of order"
      require (B.all (==0) lastRecord) "last console slot is not pristine"
      pure (Console position before after)
    _ -> die "invalid console controls layout"

data Attempt = Attempt Slot Slot Tick Tick deriving (Eq, Show)

attempt :: Console -> Console -> Either String Attempt
attempt (Console first@(Slot p) before _) (Console lastSlot@(Slot q) _ after)
  | p >= q || q-p > 1200 = Left "no bounded increasing cursor interval; no attempt admitted"
  | before >= after = Left "no increasing stock tick interval"
  | otherwise = Right (Attempt first lastSlot before after)

attemptWindows :: Attempt -> [Window]
attemptWindows (Attempt (Slot p) (Slot q) _ _) =
  window consoleBase 32 "stock console cursor before record extraction"
  : cut (Address (consoleBase + 0x34 + 16*p)) (Bytes (16*(q-p))) (15*16) "bracketed console slots"
  ++ [window consoleTailHeader 32 "stock console cursor after record extraction", consoleLastSlot]

data SendKind = AfRequest | AfResult deriving (Eq, Show)
data Send = Send Slot Tick SendKind deriving (Eq, Show)

send :: Slot -> B.ByteString -> Maybe Send
send slot b
  | B.index b 0 /= 0x0f || word b 8 /= 0 = Nothing
  | otherwise = Send slot (Tick (word b 12)) <$> case word b 4 of
      0x3b0d032b -> Just AfRequest
      0x13a52b03 -> Just AfResult
      _ -> Nothing

consoleReport :: Attempt -> Capture -> IO ()
consoleReport value@(Attempt (Slot p) hi before after) capture = do
  rows <- mapM (readWindow capture 0) (attemptWindows value)
  case rows of
    start:rest | lastRecord:end:body <- reverse rest -> do
      startSlot <- either die pure (cursor start)
      endSlot <- either die pure (cursor end)
      require (startSlot >= hi && endSlot >= startSlot) "cursor wrapped or reset during extraction"
      require (B.all (==0) lastRecord) "last console slot is not pristine"
      let records = concatMap (\b -> [B.take 16 (B.drop i b) | i <- [0,16..B.length b-1]]) (reverse body)
          sends = [message | (slot,b) <- zip [p..] records, Just message <- [send (Slot slot) b]]
      require (all (\b -> B.index b 0 /= 0) records) "empty slot in the bracketed interval"
      require (all (\(Send _ t _) -> before <= t && t <= after) sends) "AF message tick is outside the bracket"
      forM_ sends print
      case sends of
        [Send _ requestTick AfRequest, Send _ resultTick AfResult] | requestTick <= resultTick ->
          putStrLn "one ordered request/result send pair in the bracket; optical result requires owner observation"
        _ -> putStrLn "no unique ordered AF request/result pair in the bracket"
    _ -> die "incomplete console capture"

withAttempt :: FilePath -> FilePath -> (Attempt -> IO ()) -> IO ()
withAttempt before after action = do
  p <- readConsole (Capture before)
  q <- readConsole (Capture after)
  either die action (attempt p q)

main :: IO ()
main = getArgs >>= \args -> case args of
  ["plan", "heap", path] -> writePlan path heapWindows
  ["plan", "stack-map", path] -> writePlan path stackMap
  ["plan", "console", path] -> writePlan path consoleWindows
  ["plan", "stacks", mapping, path] -> readStackMap (Capture mapping) >>= writePlan path . concatMap stackWindows
  ["plan", "console-slots", before, after, path] -> withAttempt before after (writePlan path . attemptWindows)
  ["heap", capture, passes] | Just n <- readMaybe passes, n >= 1 && n <= 600 -> heapReport (Capture capture) n
  ["stacks", mapping, capture] -> readStackMap (Capture mapping) >>= (`stackReport` Capture capture)
  ["console-controls", capture] -> readConsole (Capture capture) >>= print
  ["console", before, after, capture] -> withAttempt before after (`consoleReport` Capture capture)
  _ -> die "camera-observe: plan (heap|stack-map|console) OUT | plan stacks MAP OUT | plan console-slots BEFORE AFTER OUT | heap CAPTURE PASSES | stacks MAP CAPTURE | console-controls CAPTURE | console BEFORE AFTER CAPTURE"
