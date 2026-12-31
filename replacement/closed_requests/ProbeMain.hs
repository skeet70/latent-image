{-# LANGUAGE OverloadedStrings #-}

-- | closed-requests-check RUNNER FFBOOT UNIT_ELF PROBE_ELF OUTPUT
--
-- Stock's callers against the refusals of `//replacement/closed_requests`, laid over FFBOOT. Every refused request that
-- promises an answer gives one, with a failure, through stock's own callback. Then stock's wireless screens are walked
-- through every state their inputs reach: no input may end in a message to a removed task or in requests without end, and
-- every state must have a way out.
module Main (main) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Aeson (encode, object, (.=))
import Data.Bits (shiftL, (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.Maybe (fromMaybe)
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Numeric (showHex)
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

base :: Word32
base = 0x4d000

put :: Word32 -> B.ByteString -> B.ByteString -> B.ByteString
put at part bytes = let place = fromIntegral (at - base) in B.take place bytes <> part <> B.drop (place + B.length part) bytes

-- | What the screens call outside themselves: drawing, posts to Task 4 that only refresh, file and image services.
-- Each returns 0.
silent :: [Word32]
silent = [0x64982c, 0x6d15d4, 0x70f8fc, 0x71cd30, 0x723cb8, 0x72b680, 0x120bc20, 0x120c1a8, 0x121c968, 0x121ce80, 0x121d578, 0x121df50, 0x121e624, 0x121eb68, 0x1220424, 0x122058c, 0x1228b28, 0x12294b4, 0x125710c, 0x12574fc, 0x12575bc]

-- | Outside services that return a picture's record; here one of zeros.
pictures :: [Word32]
pictures = [0x121f3d0, 0x1225800, 0x12570e0]

send :: Word32
send = 0x72503c

stockCode :: [(String, Extent)]
stockCode =
  [ ("machine-step", Extent 0x11e8bf8 0x11e8cd4), ("actions", Extent 0x1208000 0x120b400), ("events", Extent 0x12142f8 0x1215400)
  , ("machine-tables", Extent 0x12154b8 0x121a73c), ("search-callbacks", Extent 0x121a73c 0x121af60), ("wireless", Extent 0x1257600 0x125a300)
  , ("search-requests", Extent 0x1274640 0x1274704), ("network-requests", Extent 0x13eac20 counts), ("more-network-requests", Extent (counts + 24) 0x13ed918)
  , ("strings", Extent 0x721b04 0x722400), ("service-calls", Extent 0xecc774 0xecc834), ("service-handlers", Extent 0xdbd124 0xdbe168)
  , ("service-result", Extent 0xdba464 0xdba48c), ("service-send", Extent 0xd82798 0xd827e8), ("service-refusals", Extent 0x1406204 0x14062d0) ]

counts :: Word32
counts = 0x13eb3f8

-- | Entry, the register of the callback, stock's callback and the event Task 4 gets.
network :: [(Word32, Int, Word32, Word32)]
network = [(0x13eac20, 1, 0x12577b0, 0xe600), (0x13eacb0, 0, 0x1257738, 0xe601), (0x13ead1c, 3, 0x1257798, 0xe602), (0x13eadf8, 0, 0x1257780, 0xe603), (0x13eaed0, 0, 0x1257768, 0xe609), (0x13eaf3c, 0, 0x1257750, 0xe60a), (0x13eafa8, 1, 0x12576f0, 0xe615), (0x13eb030, 0, 0x12576d8, 0xe616), (0x13eb09c, 1, 0x12576c0, 0xe617), (0x13eb13c, 1, 0x12576a8, 0xe618), (0x13eb1d8, 2, 0x1257690, 0xe619), (0x13eb3e8, 1, 0x1257660, 0xe607), (0x13eb4b4, 0, 0x1257720, 0xe608), (0x13ed5fc, 1, 0x1257708, 0xe604), (0x13ed68c, 2, 0x1257660, 0xe607), (0x13ed7c4, 3, 0x1257678, 0xe61e), (0x13ed86c, 1, 0x1257660, 0xe607)]

search :: [(Word32, Word32, Word32)]
search = [(0x127465c, 0x121af38, 0xcf01), (0x1274694, 0x121ae98, 0xcf02), (0x1274678, 0x121ae48, 0xcf04), (0x12746b0, 0x121aec0, 0xcf05), (0x12746e8, 0x121af10, 0xcf06), (0x12746cc, 0x121aee8, 0xcf07), (0x1274640, 0x121ae70, 0x4f08)]

-- | Stock's calls of the service handlers, and the one handler that only another handler called.
service :: [Word32]
service = [0xecc774, 0xecc78c, 0xecc7a4, 0xecc7bc, 0xecc7d4, 0xecc7ec, 0xecc804, 0xecc81c, 0xdbd124]

region :: String -> Word32 -> B.ByteString -> DataRegion
region name at bytes = DataRegion name at bytes bytes

memory :: Word32 -> Observation -> B.ByteString
memory at observation = maybe B.empty unhex (lookup (hexWord at) (observationMemory observation))
  where
    unhex ('0' : 'x' : text) = unhex text
    unhex text = B.pack (pairs text)
    pairs (a : b : rest) = fromIntegral (16 * digit a + digit b) : pairs rest
    pairs _ = []
    digit c = fromMaybe 0 (lookup c (zip "0123456789abcdef" [0 :: Int ..]))

wordsOf :: B.ByteString -> [Word32]
wordsOf bytes = case B.unpack (B.take 4 bytes) of
  [a, b, c, d] -> (fromIntegral a .|. fromIntegral b `shiftL` 8 .|. fromIntegral c `shiftL` 16 .|. fromIntegral d `shiftL` 24) : wordsOf (B.drop 4 bytes)
  _ -> []

symbol :: E.Elf -> String -> IO Word32
symbol elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
  [at] -> pure (fromIntegral at)
  _ -> fail ("no single " ++ name)

main :: IO ()
main = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, unitPath, probePath, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    createDirectoryIfMissing True output
    boot <- B.readFile bootPath
    unit <- B.readFile unitPath >>= either fail pure . E.parseElf
    probe <- B.readFile probePath >>= either fail pure . E.parseElf
    [walkEntry, askEntry, sendEntry, reportAt, stateEnd, recordAt] <- mapM (symbol probe) ["xm1_probe_walk", "xm1_probe_ask", "xm1_probe_send", "xm1_probe_report", "probe_state_end", "xm1_probe_picture"]
    let sections = [s | s <- E.elfSections unit, E.sectionAllocated s, E.sectionSize s > 0]
        laid = foldl (\bytes s -> put (E.sectionAddress s) (B.take (fromIntegral (E.sectionSize s)) (B.drop (fromIntegral (E.sectionOffset s)) (E.elfBytes unit))) bytes) (B.take 0x1460000 (B.drop (fromIntegral base) boot)) sections
        image = foldl (\bytes (at, instructions) -> put at (words32le instructions) bytes) laid ((send, [0xe51ff004, sendEntry]) : [(at, [0xe3a00000, 0xe12fff1e]) | at <- silent]
          ++ [(at, [load 0xe3000000 (recordAt `mod` 0x10000), load 0xe3400000 (recordAt `div` 0x10000), 0xe12fff1e]) | at <- pictures])
        load opcode part = opcode .|. ((part `div` 0x1000) `shiftL` 16) .|. (part `mod` 0x1000)
        slice low size = B.take size (B.drop (fromIntegral (low - base)) (B.drop (fromIntegral base) boot))
        small = [("silent-" ++ showHex at "", Extent at (at + 8)) | at <- send : silent] ++ [("picture-" ++ showHex at "", Extent at (at + 12)) | at <- pictures]
        probeCode = [s | s <- E.elfSections probe, E.sectionAllocated s, E.sectionSize s > 0, E.sectionType s /= 8]
        code = Code
          { codeImageBase = base
          , codeExtents = [("probe", Extent (minimum (map E.sectionAddress probeCode)) (maximum [E.sectionAddress s + E.sectionSize s | s <- probeCode]))]
          , codeStockFunctions = []
          , codeRetained = stockCode ++ small
          , codeRetainedFunctions = [(low, high - low) | (_, Extent low high) <- stockCode ++ small] }
        ram = [region "machines" 0x14ea400 (slice 0x14ea400 0x1000), region "screens" 0x1514000 (slice 0x1514000 0x2000), region "counts" counts (B.replicate 24 0)]
        run name state extra call = do
          observed <- runRoleWithin (Limits 4000000 10000) runner output code image (Owned "refused" probe) [Scenario name (callEntry call) (region "probe-state" stateBase state : ram ++ extra) [call] [] [] Nothing]
          case observed of
            [one] | observationRunnerStatus one == "returned" -> pure one
                  | otherwise -> fail (name ++ " stopped: " ++ observationRunnerStatus one ++ " " ++ show (take 6 (observationMismatches one)) ++ " " ++ show (observationRegisters one))
            _ -> fail "no observation"
        fresh = B.replicate (fromIntegral (stateEnd - stateBase)) 0
        rowsAt = 0xd00000
        asked = [(entry, [if index == register then callback else 0 | index <- [0 .. 3]], [0, 1, 4, event, 0xfffffff6]) | (entry, register, callback, event) <- network]
          ++ [(entry, [rowsAt + 0x1000 + 4 * index, 0, 0, 0], [0, 1, 4, event, 0xffffffff]) | (index, (entry, _, event)) <- zip [0 ..] search]
          ++ [(entry, [0, 0, 0, 0], [0xffffff01, 1, 36, 0x3408, 0x80000000]) | entry <- service] ++ [(0x1406204, [0, 0, 0, 0], [1, 0])]
        rows = B.concat [words32le (entry : registers ++ replicate 5 0xeeeeeeee) | (entry, registers, _) <- asked]
        blocks = words32le [callback | (_, callback, _) <- search]
        askData = B.take 0x1000 (rows <> B.replicate 0x1000 0) <> blocks
    answered <- run "ask" fresh [region "rows" rowsAt askData] (Call askEntry [rowsAt, fromIntegral (length asked)] [] True)
    let wanted = [want | (_, _, want) <- asked]
        found = [take 5 (drop (10 * index + 5) (wordsOf (memory rowsAt answered))) | index <- [0 .. length asked - 1]]
        wrong = [(entry, got) | ((entry, _, _), got, want) <- zip3 asked found wanted, take (length want) got /= want]
        tally = wordsOf (memory counts answered)
        tallied = take 4 tally == [fromIntegral (length search), fromIntegral (length network), fromIntegral (length service), 1]
    forM_ wrong $ \(entry, got) -> putStrLn ("WRONG " ++ hexWord entry ++ " answered " ++ unwords (map hexWord got))
    putStrLn (show (length asked) ++ " refusals called as stock calls them, " ++ show (length wrong) ++ " wrong; counts " ++ (if tallied then "right" else "WRONG"))
    let walk :: Int -> B.ByteString -> IO [Word32]
        walk turn state = do
          observed <- run ("walk-" ++ show turn) state [] (Call walkEntry [] [] True)
          let after = memory stateBase observed
              report = wordsOf (B.drop (fromIntegral (reportAt - stateBase)) after)
          if take 1 report /= [0] || report !! 8 /= 0 || turn > 300 then pure report else walk (turn + 1) after
    report <- walk 0 fresh
    (done, nodes, steps, requests, answers, most, stuck, problem, detail) <- case report of
      a : _ : b : c : d : e : f : g : i : j : _ -> pure (a, b, c, d, e, f, g, i, j)
      _ -> fail "the probe's report is short"
    let perEvent = [(0xe600 + index, count) | (index, count) <- zip [0 :: Int ..] (take 32 (drop 10 report)), count > 0]
        ended = [(value, count) | (value, count) <- zip [0 :: Int ..] (take 16 (drop 42 report)), count > 0]
        halves word = [word `mod` 0x10000, word `div` 0x10000]
        states = take (fromIntegral (min 16 stuck)) (chunks 8 (concatMap halves (drop 58 report)))
        good = null wrong && tallied && done == 1 && problem == 0 && requests == answers && stuck == 0 && requests > 0
    putStrLn (show nodes ++ " states, " ++ show steps ++ " inputs, " ++ show requests ++ " refused requests, " ++ show answers ++ " answers, at most " ++ show most ++ " after one input")
    putStrLn ("events " ++ unwords [showHex event (":" ++ show count) | (event, count) <- perEvent] ++ "; ends " ++ show ended)
    putStrLn ("problem " ++ show problem ++ " " ++ hexWord detail ++ "; states without a way out " ++ show stuck)
    forM_ states print
    forM_ (takeWhile ((/= 0) . sum) (take 128 (chunks 8 (concatMap halves (drop 122 report))))) $ \row -> putStrLn ("  " ++ unwords [showHex (fromIntegral half' :: Int) "" | half' <- row])
    let document = object
          [ "suite" .= ("closed-requests" :: String), "passed" .= good, "ffboot_sha256" .= sha256Hex (sha256 boot), "requests_refused" .= length asked, "wrong" .= map (hexWord . fst) wrong
          , "states" .= nodes, "inputs" .= steps, "network_requests" .= requests, "answers" .= answers, "problem" .= problem, "without_exit" .= stuck ]
    BL.writeFile (output </> "report.json") (encode document)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "closed-requests.json") (encode document))
    unless good exitFailure
  _ -> fail "usage: closed-requests-check RUNNER FFBOOT UNIT_ELF PROBE_ELF OUTPUT"
  where
    stateBase = 0xc10000 :: Word32
    chunks size list = case splitAt size list of
      (_, []) -> [fst (splitAt size list) | not (null list)]
      (one, rest) -> one : chunks size rest
