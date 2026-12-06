{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Differential cases for replacement/render_adapter/present.rs: stock 0x00d3d894 entered with event 0x816 and
-- the owned rb_render_present, over every node of the stock switch, and stock 0x00d40094 against
-- rb_render_present_d40094. Every callee is a scripted stub answering from the scenario; every memory word either
-- side may touch is its own region. Per node the stock side is explored path by path: each new stock path (its
-- executed and condition bitmaps) varies every cell it read and every callee answer it consumed. The owned side
-- must reproduce each path's events, registers and memory exactly, and every case body of the switch must be
-- covered: all its instruction words executed and every conditional word both passed and failed.
module PresenterArmCases (main) where

import Control.Concurrent (forkIO, newEmptyMVar, putMVar, takeMVar)
import Control.Exception (SomeException, try)
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, object, (.=))
import qualified Data.Aeson.Key as K
import Data.Bits (shiftL, shiftR, testBit, (.&.))
import qualified Data.ByteString as B
import Data.Int (Int32)
import Data.IORef (atomicModifyIORef', newIORef, readIORef)
import Data.List (sort)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.NativeCase (caseOutputBytes, loadCase, runCase)
import Emulation.RenderCases (addressText)
import qualified Emulation.Sha256 as Sha
import FujiAF.Host (ensure, failH, get, jsonRead, keys, list, runBounded, str)
import FujiAF.JSON (encodeCanonical)
import Numeric (readHex)
import System.Directory (createDirectoryIfMissing, doesFileExist, makeAbsolute, removeDirectoryRecursive)
import System.Environment (getArgs)
import System.FilePath ((</>))
import Text.Printf (printf)

data Entry = Arm | Forward deriving (Eq, Ord, Show)
data Width = WordCell | ByteCell deriving (Eq, Ord, Show)
data Cell = Cell {cellAddress :: Word32, cellWidth :: Width} deriving (Eq, Ord, Show)
-- | A scenario input: a memory cell, the answer of a getter by its address, or 0xd3cdfc's answer for one range.
data Knob = Memory Cell | Returns Word32 | Range Word32 Word32 deriving (Eq, Ord, Show)
type Scenario = M.Map Knob Word32
type Call = (Word32, [Word32])

presenterBase, presenterBytes, forwardBase, forwardBytes, armEnd, exitAddress, stackBase, candidateBase :: Word32
presenterBase = 0x00d3d894
presenterBytes = 10240
forwardBase = 0x00d40094
forwardBytes = 0x134
armEnd = forwardBase
exitAddress = 0x01700000
stackBase = 0x02000000
candidateBase = 0x01800000

-- | Every cell the stock arm or 0xd40094's 0x816 path reads or writes, with the values its comparisons separate
-- (`I5:d3e2e0-d40094`, `I5:d40094-d401c4`); the first is the default.
cells :: [(Cell, [Word32])]
cells =
  [ (word 0x0094f650, [0, 2, 1, 3, 15]), (word 0x0094f664, [0, 0x20e, 0x13a]), (word 0x0094f66c, [0, 0xf000])
  , (word 0x009500ec, [0, 3, 4, 5, 6]), (byte 0x00950110, [0, 1]), (word 0x009504a8, [0]), (word 0x00952a6c, [0, 1])
  , (word 0x009542a0, [0, 1]), (word 0x009542a4, [0, 1]), (word 0x00954508, [0, 1]), (word 0x00954524, [0])
  , (word 0x00954cf4, [0, 1]), (byte 0x00954cfc, [0, 1, 2]), (word 0x00956838, [0, 0x2c]), (word 0x00956934, [0, 2, 1])
  , (word 0x00956938, [0, 1, 2]), (word 0x0095693c, [0, 0xd0, 0xd1, 0xd2]), (word 0x00956974, [0, 3, 4, 5, 6, 7])
  , (byte 0x00956b70, [0, 1]), (word 0x01467a08, [0, 1]), (word 0x01467a14, [0, 0xdc]), (word 0x01467a30, [0, 2])
  , (word 0x01467a54, [0, 1]) ]
  where word address = Cell address WordCell; byte address = Cell address ByteCell

-- | Stubbed callees and the argument registers each takes.
callees :: [(Word32, Int)]
callees =
  [ (0x00635944, 1), (0x0061d154, 0), (0x0061d1f4, 0), (0x0061d244, 0), (0x006394d0, 0), (0x0061c93c, 2)
  , (0x00d38d98, 1), (0x00d297ac, 1), (0x00d3cdfc, 2), (0x00d38d28, 1), (0x00d18640, 0), (0x00d1f0e0, 0)
  , (0x00d18bc4, 0), (0x00d15904, 0), (0x0061d018, 0), (0x0061d1a4, 0), (0x0063c28c, 1), (0x00d3b198, 3) ]

-- | The answers a getter's comparisons separate.
answers :: Word32 -> [Word32]
answers 0x0061d1f4 =
  [ 0, 5, 0xb6, 0xf5, 0x12e, 0x12f, 0x131, 0x133, 0x134, 0x135, 0x168, 0x169, 0x185, 0x21a, 0x21b, 0x21c, 0x21d
  , 0x220, 0x238, 0x249, 0x24b, 0x24c, 0x24d, 0x24e ]
answers 0x0061d244 = [0, 3, 0x80, 0x9c]
answers 0x006394d0 = [0, 1]
answers 0x0061c93c = [0, 1, 2]
answers 0x0061d018 = [0, 1]
answers 0x0061d1a4 = [0, 4]
answers 0x0063c28c = [0, 1]
answers _ = [0]

values :: Knob -> [Word32]
values (Memory cell) = maybe [0] id (lookup cell cells)
values (Returns address) = answers address
values (Range _ _) = [0, 1]

setting :: Scenario -> Knob -> Word32
setting scenario knob = M.findWithDefault (defaultValue knob) knob scenario

defaultValue :: Knob -> Word32
defaultValue knob = case values knob of value : _ -> value; [] -> 0

respond :: Scenario -> Word32 -> Call -> Word32
respond _ node (0x0061d154, _) = node
respond scenario _ (0x00d3cdfc, [low, high]) = setting scenario (Range low high)
respond scenario _ (address, _) = setting scenario (Returns address)

cellRegion :: Cell -> String
cellRegion cell = "cell-" ++ drop 2 (addressText (cellAddress cell))

-- | A byte cell's other three bytes hold 0xa5, so a word read of it differs from a byte read.
cellBytes :: Scenario -> Cell -> B.ByteString
cellBytes scenario cell = case cellWidth cell of
  WordCell -> wordBytes value
  ByteCell -> B.pack [fromIntegral value, 0xa5, 0xa5, 0xa5]
  where value = setting scenario (Memory cell)

wordBytes :: Word32 -> B.ByteString
wordBytes value = B.pack [fromIntegral (value `shiftR` shift) | shift <- [0, 8, 16, 24]]

wordAt :: B.ByteString -> Int -> Word32
wordAt bytes offset = sum [fromIntegral (B.index bytes (offset + i)) `shiftL` (8 * i) | i <- [0 .. 3]]

hexWord :: String -> IO Word32
hexWord text = case readHex (drop 2 text) of
  [(value, "")] -> pure value
  _ -> failH ("not a hexadecimal word: " ++ text)

hexField :: String -> IO B.ByteString
hexField text = B.pack <$> mapM pair (chunks text)
  where
    chunks (a : c : rest) = [a, c] : chunks rest
    chunks _ = []
    pair digits = case readHex digits of [(value, "")] -> pure value; _ -> failH "invalid bitmap"

digest :: B.ByteString -> String
digest = Sha.sha256Hex . Sha.sha256

data Candidate = Candidate {candidateBytes :: B.ByteString, candidateSpans :: [(Word32, Word32)], candidateEntries :: M.Map String Word32}

data Setup = Setup {setupPresenter :: B.ByteString, setupCandidate :: Candidate, setupRunner :: FilePath}

data Side = Stock | Owned deriving (Eq, Show)

-- | The expectation a final case carries; exploration runs read the observation alone.
data Expected = Explore | Exact Value

entryAddress :: Setup -> Side -> Entry -> Word32
entryAddress _ Stock Arm = presenterBase
entryAddress _ Stock Forward = forwardBase
entryAddress setup Owned entry = candidateEntries (setupCandidate setup) M.! symbolOf entry
  where symbolOf Arm = "rb_render_present"; symbolOf Forward = "rb_render_present_d40094"

initialRegisters :: [(String, Word32)]
initialRegisters =
  ("r0", 0x816) : [("r" ++ show i, 0x01010101 * fromIntegral i) | i <- [1 .. 12 :: Int]]
    ++ [("sp", stackBase + 0x1000), ("lr", exitAddress), ("cpsr", 0x10)]

-- | Writes one case and its cell artifact into @directory@, which holds `presenter.bin` and `candidate.bin`.
writeCase :: Setup -> FilePath -> String -> Side -> Entry -> Word32 -> Scenario -> [Call] -> Expected -> IO FilePath
writeCase setup directory ident side entry node scenario calls expected = do
  let cellImage = B.concat [cellBytes scenario cell | (cell, _) <- cells]
      cellArtifact = "cells-" ++ take 16 (digest cellImage) ++ ".bin"
      artifacts = [("cells" :: String, cellArtifact, cellImage)] ++ case side of
        Stock -> [("presenter", "presenter.bin", setupPresenter setup)]
        Owned -> [("candidate", "candidate.bin", candidateBytes (setupCandidate setup))]
  present <- doesFileExist (directory </> cellArtifact)
  unless present (B.writeFile (directory </> cellArtifact) cellImage)
  let region ident' address size permissions initial =
        object ["id" .= (ident' :: String), "address" .= addressText address, "size" .= (size :: Int), "permissions" .= (permissions :: String), "initial" .= initial]
      slice artifact offset size = object ["artifact" .= (artifact :: String), "offset" .= (offset :: Int), "length" .= (size :: Int)]
      zero = object ["zero" .= True]
      cellRegions = [region (cellRegion cell) (cellAddress cell) 4 "rw" (slice "cells" (4 * i) 4) | (i, (cell, _)) <- zip [0 ..] cells]
      code = case side of
        Stock -> [region "presenter" presenterBase (B.length (setupPresenter setup)) "rx" (slice "presenter" 0 (B.length (setupPresenter setup)))]
        Owned -> let bytes = candidateBytes (setupCandidate setup) in [region "candidate" candidateBase (B.length bytes) "rx" (slice "candidate" 0 (B.length bytes))]
      regions = code ++ [region "return" exitAddress 4 "rx" zero, region "stack" stackBase 0x2000 "rw" zero] ++ cellRegions
      functions = case side of
        Stock -> [(presenterBase, presenterBytes), (forwardBase, forwardBytes)]
        Owned -> candidateSpans (setupCandidate setup)
      binding names = object [K.fromString name .= addressText value | (name, value) <- names]
      argumentNames address = maybe [] (\count -> ["r" ++ show i | i <- [0 .. count - 1]]) (lookup address callees)
      scripted address = [c | c@(target, _) <- calls, target == address]
      stubCall (address, arguments) = object
        [ "inputs" .= binding (zip (argumentNames address) (arguments ++ repeat 0))
        , "outputs" .= binding [("r0", respond scenario node (address, arguments))]
        , "reads" .= ([] :: [Value]), "writes" .= ([] :: [Value]) ]
      stubs = [object ["address" .= addressText address, "calls" .= map stubCall (scripted address)] | (address, _) <- callees]
      expectedValue = case expected of
        Explore -> object ["status" .= ("returned" :: String), "registers" .= binding [("pc", exitAddress)], "memory" .= ([] :: [Value]), "events" .= ([] :: [Value])]
        Exact value -> value
      document = object
        [ "schema_version" .= (2 :: Int), "id" .= ident, "origin" .= ("stock" :: String), "access_coverage" .= True
        , "provenance" .= ("Stock presenter bytes from image 5 (I5:d3d894-d401c8) or the owned present-case-image; scripted callee answers and cell values from the scenario; owned expectations are the stock observation of the same scenario." :: String)
        , "cpu" .= object ["architecture" .= ("arm" :: String), "model" .= ("cortex-r5f" :: String), "mode" .= ("arm" :: String), "endian" .= ("little" :: String)]
        , "artifacts" .= [object ["id" .= artifact, "path" .= file, "size" .= B.length bytes, "sha256" .= digest bytes] | (artifact, file, bytes) <- artifacts]
        , "entry" .= addressText (entryAddress setup side entry), "exit" .= addressText exitAddress
        , "registers" .= binding initialRegisters
        , "regions" .= regions
        , "functions" .= [object ["address" .= addressText address, "size" .= size] | (address, size) <- functions]
        , "stubs" .= stubs
        , "limits" .= object ["instructions" .= (200000 :: Int), "wall_ms" .= (5000 :: Int)]
        , "expected" .= expectedValue
        , "exclusions" .= (["Callees are scripted stubs answering from the scenario; their own behaviour is not compared.", "The stack below entry SP is each side's private frame. r0-r3, r12 and the flags at return are not compared: 0xd3d894 and 0xd40094 return no value."] :: [String]) ]
      path = directory </> ident ++ ".json"
  B.writeFile path (encodeCanonical document)
  pure path

data Observation = Observation
  { observedStatus :: String, observedCalls :: [Call], observedRead :: S.Set Word32
  , observedExecuted :: M.Map Word32 (B.ByteString, B.ByteString, B.ByteString)
  , observedRegisters :: M.Map String Word32, observedValue :: Value }

-- | Runs a case without judging it.
observe :: FilePath -> FilePath -> IO Observation
observe runner path = do
  (c, _, wire, _) <- loadCase path
  cap <- caseOutputBytes c
  (timed, _, out, err) <- runBounded 20000000 cap runner [] wire
  ensure (not timed) ("runner timed out on " ++ path)
  value <- either (\e -> failH (show (e :: SomeException) ++ ": " ++ show err)) pure =<< try (jsonRead out)
  calls <- forM (list (get value "events")) $ \event -> do
    address <- hexWord (str (get event "address"))
    let inputs = get event "inputs"
    arguments <- mapM (\name -> hexWord (str (get inputs name))) (sort (keys inputs))
    pure (address, arguments)
  readCells <- fmap concat $ forM (list (get value "coverage")) $ \row -> do
    bitmap <- hexField (str (get row "read"))
    let ident = str (get row "id")
    case ident of
      'c' : 'e' : 'l' : 'l' : '-' : digits | B.any (/= 0) bitmap -> (: []) <$> hexWord ("0x" ++ digits)
      _ -> pure []
  executed <- fmap M.fromList $ forM (list (get value "executed")) $ \row -> do
    base <- hexWord (str (get row "base"))
    bitmaps <- (,,) <$> hexField (str (get row "executed")) <*> hexField (str (get row "condition_passed")) <*> hexField (str (get row "condition_failed"))
    pure (base, bitmaps)
  registers <- fmap M.fromList $ forM (keys (get value "registers")) $ \name -> (,) name <$> hexWord (str (get (get value "registers") name))
  pure (Observation (str (get value "status")) calls (S.fromList readCells) executed registers value)

-- | The stock call a stub_contract stop is at: the `bl` at pc and the argument registers its callee takes.
stoppedCall :: B.ByteString -> Observation -> IO Call
stoppedCall presenter observation = do
  let register name = M.findWithDefault 0 name (observedRegisters observation)
      pc = register "pc"
      offset = fromIntegral (pc - presenterBase)
  ensure (pc >= presenterBase && offset + 4 <= B.length presenter) ("stock stopped outside the presenter at " ++ addressText pc)
  let instruction = wordAt presenter offset
      displacement = (instruction .&. 0x00ffffff) `shiftL` 8
      target = pc + 8 + fromIntegral ((fromIntegral displacement :: Int32) `shiftR` 6)
  ensure (instruction .&. 0xff000000 == 0xeb000000) ("stock stopped at a non-bl word " ++ addressText pc)
  count <- maybe (failH ("stock called an unscripted callee " ++ addressText target)) pure (lookup target callees)
  pure (target, [register ("r" ++ show i) | i <- [0 .. count - 1]])

-- | The call sequence the stock side makes under @scenario@, each call answered as the scenario answers it. A run
-- stopping at an unscripted call adds that call, read from the stop registers, after the calls consumed.
settle :: Setup -> FilePath -> Entry -> Word32 -> Scenario -> [Call] -> IO ([Call], Observation)
settle setup directory entry node scenario = go (64 :: Int)
  where
    go 0 _ = failH ("no settled call sequence for " ++ show (entry, node, M.toList scenario))
    go remaining predicted = do
      observation <- observe (setupRunner setup) =<< writeCase setup directory "explore" Stock entry node scenario predicted Explore
      let consumed = observedCalls observation
          pc = M.findWithDefault 0 "pc" (observedRegisters observation)
      case observedStatus observation of
        "returned" | consumed == predicted -> pure (predicted, observation)
                   | otherwise -> go (remaining - 1) consumed
        "stub_contract"
          | pc == exitAddress -> go (remaining - 1) consumed
          | otherwise -> do
              call <- stoppedCall (setupPresenter setup) observation
              go (remaining - 1) (consumed ++ [call] ++ drop (length consumed + 1) predicted)
        status -> failH ("stock stopped with " ++ status ++ " at " ++ addressText pc ++ " for " ++ show (entry, node, M.toList scenario))

type Signature = [(Word32, (B.ByteString, B.ByteString, B.ByteString))]

data Path = Path {pathScenario :: Scenario, pathCalls :: [Call], pathObservation :: Observation}

-- | Every stock path from the default scenario reachable by changing one input a new path read.
explore :: Setup -> FilePath -> Entry -> Word32 -> IO [Path]
explore setup directory entry node = go [(M.empty, [])] (S.singleton M.empty) M.empty
  where
    go [] _ found = pure (M.elems found)
    go ((scenario, guess) : rest) visited found = do
      (calls, observation) <- settle setup directory entry node scenario guess
      let signature = M.toList (observedExecuted observation) :: Signature
      if M.member signature found
        then go rest visited found
        else do
          let knobs = S.toList (S.fromList ([Memory cell | (cell, _) <- cells, S.member (cellAddress cell) (observedRead observation)]
                ++ [knob | (address, arguments) <- calls, knob <- case (address, arguments) of
                      (0x00d3cdfc, [low, high]) -> [Range low high]
                      _ | length (answers address) > 1 -> [Returns address]
                        | otherwise -> []]))
              neighbours = [ if value == defaultValue knob then M.delete knob scenario else M.insert knob value scenario
                           | knob <- knobs, value <- values knob, value /= setting scenario knob ]
              fresh = filter (`S.notMember` visited) neighbours
          go (rest ++ [(next, calls) | next <- fresh]) (foldr S.insert visited fresh) (M.insert signature (Path scenario calls observation) found)

-- | The owned side's expectation: the stock observation's events, preserved registers and cell memory.
exactFrom :: Observation -> IO Value
exactFrom observation = do
  let value = observedValue observation
      registers = get value "registers"
  memory <- fmap concat $ forM (list (get value "memory")) $ \row -> do
    address <- hexWord (str (get row "address"))
    pure [object ["region" .= cellRegion cell, "offset" .= (0 :: Int), "hex" .= str (get row "bytes")] | (cell, _) <- cells, cellAddress cell == address]
  pure (object
    [ "status" .= ("returned" :: String)
    , "registers" .= object [K.fromString name .= get registers name | name <- ["r4", "r5", "r6", "r7", "r8", "r9", "r10", "r11", "sp", "pc"]]
    , "memory" .= memory, "events" .= get value "events"
    , "ignored_memory" .= [object ["region" .= ("stack" :: String), "offset" .= (0 :: Int), "length" .= (0x1000 :: Int)]] ])

data Outcome = Outcome {outcomeEntry :: Entry, outcomeNode :: Word32, outcomePaths :: [Path], outcomeFailures :: [String]}

-- | Explores one node, then runs each path's stock and owned cases judged against the stock observation.
qualify :: Setup -> FilePath -> Int -> (Entry, Word32) -> IO Outcome
qualify setup output worker (entry, node) = do
  let scratch = output </> "explore" </> show worker
      cases = output </> "cases" </> show worker
      label = case entry of Arm -> "arm-n" ++ show node; Forward -> "forward-n" ++ show node
  forM_ [scratch, cases] $ \directory -> do
    createDirectoryIfMissing True directory
    B.writeFile (directory </> "presenter.bin") (setupPresenter setup)
    B.writeFile (directory </> "candidate.bin") (candidateBytes (setupCandidate setup))
  paths <- explore setup scratch entry node
  failures <- fmap concat $ forM (zip [0 :: Int ..] paths) $ \(index, path) -> do
    expected <- exactFrom (pathObservation path)
    let ident side = label ++ "-p" ++ show index ++ "-" ++ side
    results <- forM [(Stock, "stock"), (Owned, "owned")] $ \(side, name) -> do
      file <- writeCase setup cases (ident name) side entry node (pathScenario path) (pathCalls path) (Exact expected)
      (_, report) <- runCase (setupRunner setup) file
      B.writeFile (file ++ ".report") (encodeCanonical report)
      pure [ident name ++ ": " ++ str (get report "status") ++ " " ++ show (map str (list (get report "mismatches"))) | str (get report "status") /= "passed"]
    pure (concat results)
  pure (Outcome entry node paths failures)

-- * Case bodies

data Body = Body {bodyStart :: Word32, bodyNodes :: [Word32], bodyWords :: [Word32]}

-- | The switch's case bodies from the stock bytes: the jump table after `ldrls pc, [pc, r0, lsl #2]` with the
-- bound of the `cmp r0, #imm` before it, each body running to the next target or the arm's end, less the literal
-- words pc-relative loads in the function read.
caseBodies :: B.ByteString -> IO [Body]
caseBodies bytes = do
  let at address = wordAt bytes (fromIntegral (address - presenterBase))
      bound = at 0x00d3e2ec
      dispatch = at 0x00d3e2f0
  ensure (bound .&. 0xfffff000 == 0xe3500000 && bound .&. 0xf00 == 0) "0xd3e2ec is not cmp r0, #imm8"
  ensure (dispatch == 0x979ff100) "0xd3e2f0 is not ldrls pc, [pc, r0, lsl #2]"
  let count = fromIntegral (bound .&. 0xff) + 1 :: Word32
      table = [at (0x00d3e2f8 + 4 * i) | i <- [0 .. count - 1]]
      literal address word
        | word .&. 0x0f7f0000 == 0x051f0000 = Just (if testBit word 23 then address + 8 + (word .&. 0xfff) else address + 8 - (word .&. 0xfff))
        | otherwise = Nothing
      literals = S.fromList [target | address <- [presenterBase, presenterBase + 4 .. presenterBase + presenterBytes - 4], Just target <- [literal address (at address)]]
      starts = S.toAscList (S.fromList table)
      ends = drop 1 starts ++ [armEnd]
  ensure (all (\t -> t >= 0x00d3e2f8 + 4 * count && t < armEnd) starts) "jump table target outside the arm"
  pure [ Body start [node | (node, target) <- zip [0 ..] table, target == start] [a | a <- [start, start + 4 .. end - 4], S.notMember a literals]
       | (start, end) <- zip starts ends ]

data Coverage = Coverage {executedWords :: Int, totalWords :: Int, coveredOutcomes :: Int, totalOutcomes :: Int}

bodyCoverage :: B.ByteString -> [Observation] -> Body -> Coverage
bodyCoverage bytes observations body =
  let bit bitmaps pick address = any (\o -> maybe False (\triple -> let bitmap = pick triple; i = fromIntegral ((address - presenterBase) `div` 4) in i `div` 8 < B.length bitmap && testBit (B.index bitmap (i `div` 8)) (i `mod` 8)) (M.lookup presenterBase (observedExecuted o))) bitmaps
      first (x, _, _) = x; second (_, y, _) = y; third (_, _, z) = z
      conditional address = wordAt bytes (fromIntegral (address - presenterBase)) `shiftR` 28 < 0xe
      ws = bodyWords body
      conditions = filter conditional ws
  in Coverage (length (filter (bit observations first) ws)) (length ws)
       (length (filter (bit observations second) conditions) + length (filter (bit observations third) conditions)) (2 * length conditions)

complete :: Coverage -> Bool
complete c = executedWords c == totalWords c && coveredOutcomes c == totalOutcomes c

-- * Inputs

loadCandidate :: FilePath -> FilePath -> IO Candidate
loadCandidate binary symbols = do
  bytes <- B.readFile binary
  listing <- readFile symbols
  rows <- fmap concat $ forM (filter (not . null) (lines listing)) $ \line -> case words line of
    [address, size, [tag], name] -> do
      start <- hexWord ("0x" ++ address)
      count <- hexWord ("0x" ++ size)
      pure [(start, count, tag, name)]
    _ -> failH ("unsupported nm -S row: " ++ line)
  let spans = [(start, count) | (start, count, tag, _) <- rows, tag `elem` ("tTwW" :: String)]
      limit = candidateBase + fromIntegral (B.length bytes)
  ensure (all (\(start, count) -> start >= candidateBase && start + count <= limit && start `mod` 4 == 0 && count `mod` 4 == 0 && count > 0) spans) "invalid A32 candidate span"
  let entries = M.fromList [(name, start) | (start, _, tag, name) <- rows, tag == 'T', name `elem` ["rb_render_present", "rb_render_present_d40094"]]
  ensure (M.size entries == 2) "rb_render_present or rb_render_present_d40094 absent"
  pure (Candidate bytes spans entries)

-- | Runs @work@ over @items@ on @jobs@ threads, in order.
parallel :: Int -> [a] -> (Int -> a -> IO b) -> IO [b]
parallel jobs items work = do
  queue <- newIORef (zip [0 :: Int ..] items)
  results <- newIORef M.empty
  done <- newEmptyMVar
  forM_ [1 .. jobs] $ \worker -> forkIO $ do
    let loop = do
          next <- atomicModifyIORef' queue (\q -> case q of [] -> ([], Nothing); x : rest -> (rest, Just x))
          case next of
            Nothing -> pure ()
            Just (index, item) -> do
              result <- try (work worker item)
              atomicModifyIORef' results (\m -> (M.insert index result m, ()))
              loop
    loop
    putMVar done ()
  forM_ [1 .. jobs] (const (takeMVar done))
  finished <- readIORef results
  forM (M.elems finished) $ either (\e -> failH (show (e :: SomeException))) pure

main :: IO ()
main = do
  arguments <- getArgs
  (image5, binary, symbols, destination, runner, jobs) <- case arguments of
    ["--image5", image, "--candidate", binary, "--symbols", symbols, "--output", destination, "--runner", runner, "--jobs", jobs] -> pure (image, binary, symbols, destination, runner, read jobs)
    _ -> failH "usage: presenter-arm-cases --image5 ID5-00BF1A00.BIN --candidate IMAGE.bin --symbols IMAGE.symbols --output DIRECTORY --runner NATIVE-RUNNER --jobs N"
  image <- B.readFile image5
  ensure (digest image == "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a") "image5 SHA256 differs"
  let presenter = B.take (fromIntegral (presenterBytes + forwardBytes)) (B.drop (fromIntegral (presenterBase - 0x00bf1a00)) image)
  candidate <- loadCandidate binary symbols
  output <- makeAbsolute destination
  bodies <- caseBodies presenter
  let setup = Setup presenter candidate runner
      work = [(Arm, node) | node <- [0 .. 133]] ++ [(Forward, 3)]
  outcomes <- parallel jobs work (qualify setup output)
  removeDirectoryRecursive (output </> "explore")
  let observations = concatMap (map pathObservation . outcomePaths) outcomes
      coverage = [(body, bodyCoverage presenter observations body) | body <- bodies]
      failures = concatMap outcomeFailures outcomes
      caseCount = 2 * length observations
      pathsOf entry node = sum [length (outcomePaths o) | o <- outcomes, outcomeEntry o == entry, outcomeNode o == node]
      forwardWords = let ws = [forwardBase, forwardBase + 4 .. forwardBase + forwardBytes - 8] in
        length (filter (\a -> any (\o -> maybe False (\(e, _, _) -> let i = fromIntegral ((a - forwardBase) `div` 4) in testBit (B.index e (i `div` 8)) (i `mod` 8)) (M.lookup forwardBase (observedExecuted o))) observations) ws)
  forM_ coverage $ \(body, c) ->
    printf "body %s nodes %s paths %d words %d/%d outcomes %d/%d\n" (addressText (bodyStart body)) (show (bodyNodes body))
      (sum (map (pathsOf Arm) (bodyNodes body))) (executedWords c) (totalWords c) (coveredOutcomes c) (totalOutcomes c)
  printf "0xd40094: %d forward paths, %d of %d words executed\n" (pathsOf Forward 3) forwardWords ((fromIntegral forwardBytes - 4) `div` 4 :: Int)
  B.writeFile (output </> "summary.json") $ encodeCanonical $ object
    [ "cases" .= caseCount, "stock_paths" .= length observations, "failures" .= failures
    , "candidate_sha256" .= digest (candidateBytes candidate), "presenter_sha256" .= digest presenter
    , "bodies" .= [ object [ "start" .= addressText (bodyStart body), "nodes" .= bodyNodes body, "paths" .= sum (map (pathsOf Arm) (bodyNodes body))
                           , "words" .= totalWords c, "executed" .= executedWords c, "outcomes" .= totalOutcomes c, "covered" .= coveredOutcomes c ]
                  | (body, c) <- coverage ]
    , "forward" .= object ["paths" .= pathsOf Forward 3, "executed_words" .= forwardWords] ]
  mapM_ putStrLn failures
  let uncovered = [addressText (bodyStart body) | (body, c) <- coverage, not (complete c)]
  unless (null uncovered) (putStrLn ("uncovered case bodies: " ++ unwords uncovered))
  printf "%d cases (%d stock paths, each stock and owned), %d case bodies, %d failures\n" caseCount (length observations) (length bodies) (length failures)
  ensure (null failures && null uncovered) "presenter arm qualification failed"
