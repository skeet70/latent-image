{-# LANGUAGE OverloadedStrings #-}

-- | Runs a probe that calls stock's functions beside ours: the arguments are RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT. The
-- probe is linked by `probe.ld` and exports `xm1_compare(row)` and `XM1_REPORT`.
--
-- Both sides run natively. Each of the FAULTS runs has one changed word in the owned code, chosen among those that took
-- effect in the clean run; the report lists the faults that showed neither a difference nor a stop.
module Replacement.NativeCohort (Suite (..), Extent (..), compareCohort) where

import qualified ArmElf as E
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, eitherDecodeFileStrict, encode, object, withObject, (.:), (.=))
import Data.Aeson.Types (Parser, parseEither)
import Data.Bits (shiftL, testBit, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import Data.List (sortOn)
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.Sha256 (sha256, sha256Hex)
import Numeric (showHex)
import Replacement.FileService.Native
import System.Directory (createDirectoryIfMissing, doesPathExist)
import System.Environment (getArgs, lookupEnv)
import System.Exit (exitFailure)
import System.FilePath ((</>))

base :: Word32
base = 0x40000

stateBase :: Word32
stateBase = 0xc10000

data Suite = Suite
  { suiteName :: String
  , suiteCases :: Word32
  , suiteStock :: [(String, Extent)]  -- ^ Stock's code and tables the cases read.
  , suiteState :: [(String, Extent)]  -- ^ Stock's memory, zeros at the start of a case.
  , suiteOwned :: String -> Bool  -- ^ Whether a symbol's code is compared, so that faults go into it.
  , suiteImageEnd :: Word32
  }

data Row = Row {rowFunction, rowCompared, rowDifferent :: Word32, rowDetail :: [Word32]}

data Outcome = Compared Row | Stopped String

memory :: Word32 -> Observation -> B.ByteString
memory at observation = maybe B.empty unhex (lookup (hexWord at) (observationMemory observation))
  where
    unhex ('0' : 'x' : text) = fromHex text
    unhex text = fromHex text

wordsOf :: B.ByteString -> [Word32]
wordsOf bytes = case B.unpack (B.take 4 bytes) of
  [a, b, c, d] -> (fromIntegral a .|. fromIntegral b `shiftL` 8 .|. fromIntegral c `shiftL` 16 .|. fromIntegral d `shiftL` 24) : wordsOf (B.drop 4 bytes)
  _ -> []

symbol :: E.Elf -> String -> IO Word32
symbol elf name = case [E.symbolValue s | s <- E.elfSymbols elf, E.symbolName s == name] of
  [at] -> pure (fromIntegral at)
  _ -> fail ("no single " ++ name)

-- | File offsets of the instructions of the owned functions.
ownedWords :: (String -> Bool) -> E.Elf -> [(Word32, Int)]
ownedWords owned elf =
  [ (at, fromIntegral (E.sectionOffset section) + fromIntegral (at - E.sectionAddress section))
  | s <- sortOn E.symbolValue (E.elfSymbols elf)
  , E.symbolName s == "xm1_owned" || owned (E.symbolName s)
  , let start = fromIntegral (E.symbolValue s)
  , at <- [start, start + 4 .. start + fromIntegral (E.symbolSize s) - 4]
  , section <- E.elfSections elf
  , E.sectionAllocated section, E.sectionType section /= 8
  , at >= E.sectionAddress section, at < E.sectionAddress section + E.sectionSize section ]

-- | A jump becomes no jump; any other word gets another register or another immediate in its last operand.
faulted :: Int -> B.ByteString -> B.ByteString
faulted offset bytes = B.take offset bytes <> new <> B.drop (offset + 4) bytes
  where
    old = B.take 4 (B.drop offset bytes)
    new | B.index old 3 .&. 0x0f == 0x0a = B.pack [0x00, 0x00, 0xa0, 0xe1]
        | otherwise = B.cons (B.head old `xor` 1) (B.drop 1 old)

-- | The instructions whose condition passed, from the runner's report of one case.
effective :: Value -> Either String [Word32]
effective = parseEither $ withObject "report" $ \report -> do
  extents <- report .: "runner" >>= (.: "executed") :: Parser [Value]
  concat <$> mapM (withObject "extent" (\extent -> do
    start <- read <$> extent .: "base"
    passedBits <- fromHex <$> extent .: "condition_passed"
    pure [start + 4 * fromIntegral index | index <- [0 .. 8 * B.length passedBits - 1], testBit (B.index passedBits (index `div` 8)) (index `mod` 8)])) extents

fromHex :: String -> B.ByteString
fromHex (a : b : rest) = B.cons (read ['0', 'x', a, b]) (fromHex rest)
fromHex _ = B.empty

compareCohort :: Suite -> IO ()
compareCohort suite = getArgs >>= \arguments -> case arguments of
  [runner, bootPath, probePath, faultText, output] -> do
    exists <- doesPathExist output
    unless (not exists) (fail "output exists")
    createDirectoryIfMissing True output
    boot <- B.readFile bootPath
    probeBytes <- B.readFile probePath
    probe <- either fail pure (E.parseElf probeBytes)
    entry <- symbol probe "xm1_compare"
    reportAt <- symbol probe "XM1_REPORT"
    stateEnd <- symbol probe "probe_state_end"
    let image = B.take (fromIntegral (suiteImageEnd suite - base)) (B.drop (fromIntegral base) boot)
        probeCode elf = [s | s <- E.elfSections elf, E.sectionAllocated s, E.sectionSize s > 0, E.sectionType s /= 8]
        code elf = Code
          { codeImageBase = base
          , codeExtents = [("probe", Extent (minimum (map E.sectionAddress (probeCode elf))) (maximum [E.sectionAddress s + E.sectionSize s | s <- probeCode elf]))]
          , codeStockFunctions = []
          , codeRetained = suiteStock suite
          , codeRetainedFunctions = [(low, high - low) | (_, Extent low high) <- suiteStock suite] }
        zeros = B.replicate (fromIntegral (stateEnd - stateBase)) 0
        scenario row = Scenario ("row-" ++ show row) entry (DataRegion "report" stateBase zeros zeros : [DataRegion name low blank blank | (name, Extent low high) <- suiteState suite, let blank = B.replicate (fromIntegral (high - low)) 0]) [Call entry [row] [] True] [] [] Nothing
        outcome observed
          | observationRunnerStatus observed /= "returned" = Stopped (observationRunnerStatus observed)
          | otherwise = case wordsOf (B.drop (fromIntegral (reportAt - stateBase)) (memory stateBase observed)) of
              function : compared : different : detail -> Compared (Row function compared different (take 10 detail))
              _ -> Stopped "short report"
        run label elf rows = do
          createDirectoryIfMissing True (output </> label)
          observed <- runRoleWithin (Limits 4000000 10000) runner (output </> label) (code elf) image (Owned "owned" elf) (map scenario rows)
          unless (all (not . null . observationRunnerStatus) observed) (fail (label ++ ": the runner refused a case, see its report"))
          pure (map outcome observed)
        cohort = [0 .. suiteCases suite - 1]
    results <- run "compare" probe cohort
    good <- forM (zip cohort results) $ \(row, result) -> case result of
      Stopped status -> False <$ putStrLn ("STOPPED row " ++ show row ++ " " ++ status)
      Compared r -> do
        let equal = rowDifferent r == 0 && rowCompared r >= 36
        putStrLn ((if equal then "equal " else "DIFFERENT ") ++ showHex (rowFunction r) "" ++ " " ++ show (rowCompared r) ++ " inputs" ++ (if equal then "" else ", " ++ show (rowDifferent r) ++ " differ, first " ++ unwords (map (`showHex` "") (rowDetail r))))
        pure equal
    used <- forM cohort $ \row -> eitherDecodeFileStrict (output </> "compare" </> "owned" </> ("row-" ++ show row ++ "-owned.report.json")) >>= either fail pure >>= either fail pure . effective
    let places = filter ((`S.member` S.fromList (concat used)) . fst) (ownedWords (suiteOwned suite) probe)
        wanted = read faultText :: Int
        chosen = [places !! (index * length places `div` wanted) | and good, index <- [0 .. wanted - 1], not (null places)]
    faults <- forM chosen $ \(at, offset) -> do
      elf <- either fail pure (E.parseElf (faulted offset probeBytes))
      seen <- run ("fault-" ++ showHex at "") elf cohort
      let noticed = or [case result of Stopped _ -> True; Compared r -> rowDifferent r > 0 | result <- seen]
      unless noticed (putStrLn ("UNNOTICED fault at " ++ showHex at ""))
      pure (at, noticed)
    let passed = and good && length faults == wanted
        compared = sum [toInteger (rowCompared r) | Compared r <- results]
        document = object
          [ "suite" .= suiteName suite, "passed" .= passed, "ffboot_sha256" .= sha256Hex (sha256 boot), "probe_sha256" .= sha256Hex (sha256 probeBytes)
          , "functions" .= length results, "equal" .= length (filter id good), "inputs" .= compared, "effective_words" .= length places
          , "faults" .= length faults, "unnoticed" .= [showHex at "" | (at, False) <- faults] ]
    putStrLn (show (length (filter id good)) ++ " of " ++ show (length good) ++ " functions equal over " ++ show compared ++ " inputs; " ++ show (length (filter snd faults)) ++ " of " ++ show (length faults) ++ " faults noticed")
    BL.writeFile (output </> "report.json") (encode document)
    lookupEnv "XM1_RUN_RESULT" >>= mapM_ (\directory -> BL.writeFile (directory </> "compare.json") (encode document))
    forM_ [() | not passed] (const exitFailure)
  _ -> fail "usage: RUNNER STOCK_FFBOOT PROBE_ELF FAULTS OUTPUT"
