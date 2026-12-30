{-# LANGUAGE OverloadedStrings #-}
-- | witness-check-oracle RUNNER LOADER_A LOADER_B IMAGE_4 HELPER_DIR CHECK_PREFIX CHECK_SYMBOLS WORK RESULT
--
-- The runtime-helper check run whole on each core, from its hook to the stock or owned code it continues at, over the
-- pinned images. With stock's helpers and with the owned ones every pass bit is set. With one helper's seeded mutant in
-- place of the owned body, or one of its words changed on a path a single row takes (`pathFaults`), that helper's bit is
-- clear and the check names it first. HELPER_DIR holds the runs and symbols of
-- `//replacement/runtime_helpers` and its three contracts. The runner has no Thumb state, so A32 code that stores the
-- probe's words stands in for the probe, once with the passing words and once with the control's.
module Main (main) where

import Control.Monad (forM, unless)
import Data.Aeson (object, (.=))
import Data.Bits (shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.Char (toLower)
import Data.Maybe (fromMaybe)
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.NativeObservation
import Emulation.OwnedCase
import FujiAF.JSON (encodeCanonical)
import Replacement.RuntimeHelpers.Contract hiding (runs)
import qualified Replacement.RuntimeHelpers.Contract as Helpers
import Replacement.Witness.HelperCheck (CheckWord (..), Half (..), checkWord, helperName)
import System.Directory (createDirectoryIfMissing)
import System.Environment (getArgs)
import System.Exit (die, exitFailure)
import System.FilePath ((</>))

data Core = Core0 | Core1 deriving (Eq, Show, Enum, Bounded)

-- | `Fault`: helper, address and word.
data Role = Stock | Owned | Mutant Word32 | Fault Word32 Word32 Word32 deriving (Eq, Show)

-- | Owned words changed so that only the named path fails.
pathFaults :: Core -> [Role]
pathFaults core = case core of
  Core0 ->
    [ Fault 17 0x722108 0xe320f000  -- copy_bytes: no store of a 4-byte remainder
    , Fault 31 0x89bee4 0xe320f000  -- uldivmod: every quotient 0, in ldivmod's calls too
    ] ++ loader 34 0x40000
  Core1 -> loader 34 0x40000 ++ loader 39 0xd0000
  where
    -- Compare: no result for equal bytes. The divide: 1 for a dividend below the divisor.
    loader compared base = [Fault compared (base + 0x35d8) 0x104c0003, Fault (compared + 1) (base + if base == 0x40000 then 0xd9fc else 0xd9c0) 0x13a00001]

-- | The helper a role breaks.
broken :: Role -> Maybe Word32
broken role = case role of
  Mutant helper -> Just helper
  Fault helper _ _ -> Just helper
  _ -> Nothing

data Probe = ProbePasses | ItIgnored deriving (Eq, Show)

data Row = Row {rowCore :: Core, rowRole :: Role, rowProbe :: Probe} deriving (Show)

-- | An image and its base.
data Code = Code {codeBase :: Word32, codeBytes :: B.ByteString}

data Inputs = Inputs
  { stockCode, ownedCode :: [Code]
  , mutantPieces :: [(Word32, [(Word32, B.ByteString)])]  -- ^ by helper number
  , ownedStarts, checkStarts :: [Word32]
  , checkPieces :: [(Word32, B.ByteString)]
  }

images :: [Image]
images = [Image4, LoaderA, LoaderB]

-- | The helper numbers a core's rows cover.
helpersOf :: Core -> [Word32]
helpersOf Core0 = [1 .. 36]
helpersOf Core1 = [32 .. 41]

-- | Where `idiv` falls through and `idivmod` calls. The runner refuses a fall into a declared function and takes a call
-- into the middle of one.
signedCore :: Word32
signedCore = 0x89aa98

-- | Entries of stock's helpers besides the contracts', with the zero-divisor paths' trap.
stockInternal :: [Word32]
stockInternal =
  [ 0x43604, 0x43614, 0x4da60, 0x89aba8, 0x89bf0c, 0x89bf50, 0x89bf90, 0x89bf94, 0x89c484, 0x89c918, 0xd3604, 0xd3614, 0xdda24 ]

runFiles :: [(String, Word32)]
runFiles = [("check", 0xb28800), ("core1", 0x4a570), ("core1-rows", 0x49f30), ("idle-hook", 0x69cbf0), ("media-hook", 0x71fe7c)]

probeAt, block0, block1, tickCell, startTick, stackTop, stackBytes, callerAt :: Word32
callerAt = 0x00a90000
probeAt = 0xb29780
block0 = 0x40b206b0
block1 = 0x40a5b0f0
tickCell = 0x400c0800
startTick = 0x1234
stackTop = 0x00a80400
stackBytes = 0x400

ga :: Word32 -> GuestAddress
ga = GuestAddress . fromIntegral

le :: [Word32] -> B.ByteString
le = B.concat . map word32le

-- | Stores the state and the probe's two results at r0.
standIn :: Probe -> B.ByteString
standIn probe = le
  ( [0xe3a01002, 0xe5801000]  -- mov r1, #2; str r1, [r0]
      ++ [0xe3001000 .|. imm (taken .&. 0xffff), 0xe3401000 .|. imm (taken `shiftR` 16), 0xe5801004]
      ++ [0xe3001000 .|. imm (other .&. 0xffff), 0xe3401000 .|. imm (other `shiftR` 16), 0xe5801008, 0xe12fff1e] )
  where
    (taken, other) = case probe of
      ProbePasses -> (0x008e0110, 0x008e0220)
      ItIgnored -> (0x008e0330, 0x008e0330)
    imm value = (value .&. 0xf000) `shiftL` 4 .|. value .&. 0xfff

spec :: Inputs -> Row -> CaseSpec
spec inputs (Row core role probe) =
  CaseSpec
    { caseId = map (\c -> if c == ' ' then '-' else toLower c) (show core ++ "-" ++ show role ++ "-" ++ show probe)
    , caseProvenance = "X-M1 1.50 runtime helpers, stock, owned and seeded, and the witness's check of them"
    , caseExclusion = "one core; the Thumb probe is an A32 stand-in"
    , caseEntry = ga entry
    , caseExit = ga callerAt
    , caseRegions =
        [ mkRegion (RegionId ("code-" ++ show index)) (ga low) (B.length bytes) ReadExecute bytes | (index, (low, bytes)) <- zip [0 :: Int ..] code ]
          ++ [ mkRegion (RegionId "stop") (ga stop) 4 ReadExecute (le [0xe7f000f0]) | core == Core0 ]
          ++ [ mkRegion (RegionId "caller") (ga callerAt) 4 ReadExecute (le [0xe7f000f0]) ]
          ++ [ mkRegion (RegionId "stack") (ga (stackTop - stackBytes)) (fromIntegral stackBytes) ReadWrite (B.replicate (fromIntegral stackBytes) 0)
             , mkRegion (RegionId "tick") (ga tickCell) 4 ReadOnly (le [startTick])
             , mkRegion (RegionId "block") (ga (blockOf core)) 0x24 ReadWrite (B.replicate 0x24 0) ]
    , caseFunctions = concatMap functionsIn code
    , caseInitial = [(register, 0x5a5a0000 + fromIntegral (fromEnum register)) | register <- [R0 .. R12]] ++ [(Sp, stackTop), (Lr, callerAt), (Cpsr, 0x13)]
    , caseExpectedStatus = StopAddress
    , caseExpectedRegisters = [(R4, 0x5a5a0004)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just (if core == Core0 then 0x4003 else 0x4004)
    , caseKernel = Just (KernelCase (InstructionLimit 100000) (Just (ga stop)) Nothing Nothing Nothing [] [] Nothing (Just (ProvenanceRows 131072)))
    }
  where
    (entry, stop) = if core == Core0 then (0x71fe7c, 0xae0000) else (0x69cbf0, 0x69cbf4)
    pieces = case role of
      Mutant helper -> fromMaybe [] (lookup helper (mutantPieces inputs))
      Fault _ at word -> [(at, le [word])]
      _ -> []
    whole = [(codeBase image, foldl (install (codeBase image)) (codeBytes image) [piece | piece@(at, _) <- pieces ++ checkPieces inputs, inside image at])
            | image <- if role == Stock then stockCode inputs else ownedCode inputs]
    inside image at = at >= codeBase image && at < codeBase image + fromIntegral (B.length (codeBytes image))
    -- Whole loaders, the pages of image 4 the check enters, and the check's bank.
    code = [(low, cut low high) | (low, high) <- [(0x40000, 0x4dae0), (0x69cbf0, 0x69cc00), (0x71fe7c, 0x71fe80), (0x721b04, 0x722abc), (0x89aa90, 0x89c960), (0xd0000, 0xddaa0)]]
      ++ [ (0xb28800, let bytes = fromMaybe B.empty (lookup 0xb28800 (checkPieces inputs))
             in bytes <> B.replicate (fromIntegral (probeAt - 0xb28800) - B.length bytes) 0 <> standIn probe) ]
    cut low high = case [B.take (fromIntegral (high - low)) (B.drop (fromIntegral (low - base)) bytes) | (base, bytes) <- whole, base <= low, high <= base + fromIntegral (B.length bytes)] of
      [bytes] -> bytes
      _ -> error ("no image holds " ++ hexWord32 low)
    starts = S.fromList (probeAt : checkStarts inputs ++ map fst code
      ++ (if role == Stock then stockInternal ++ [at | (_, (at, _) : _) <- mutantPieces inputs] else ownedStarts inputs))
    functionsIn (low, bytes) =
      let end = low + fromIntegral (B.length bytes)
          mine = [at | at <- S.toAscList starts, low <= at, at < end]
      in [(ga at, next - at) | (at, next) <- zip mine (drop 1 mine ++ [end])]

blockOf :: Core -> Word32
blockOf core = if core == Core0 then block0 else block1

install :: Word32 -> B.ByteString -> (Word32, B.ByteString) -> B.ByteString
install base bytes (at, new) = B.take offset bytes <> new <> B.drop (offset + B.length new) bytes
  where offset = fromIntegral (at - base)

region :: String -> NativeObservation -> B.ByteString
region name observation = fromMaybe B.empty (lookup (RegionId name) (nativeMemory observation))

-- | What a run left that it should not have.
verdict :: CaseSpec -> Row -> NativeObservation -> [String]
verdict owned (Row core role probe) observation =
  ["ends " ++ show (nativeStatus observation) | nativeStatus observation /= StopAddress]
    ++ ["register " ++ show register | (register, value) <- caseInitial owned, register `notElem` changed, registerValue observation register /= value]
    ++ ["sp" | registerValue observation Sp /= (if core == Core0 then stackTop else stackTop - 4)]
    ++ ["r11 is not pushed" | core == Core1, readWordAt (region "stack" observation) (fromIntegral stackBytes - 4) /= 0x5a5a000b]
    ++ ["interrupts" | registerValue observation Cpsr .&. 0xff /= 0x13]
    ++ case broken role of
      Just helper ->
        [helperName helper ++ " passed" | passed helper] ++ ["the first failure is " ++ helperName (halfHelper half) | halfHelper half /= helper]
      _ -> [helperName helper ++ " failed" | helper <- helpersOf core, not (passed helper)] ++ ["failures are reported" | halfFailures half /= 0 || halfHelper half /= 0 || word 0x0c /= 0xc0000000]
    ++ ["pass bits of helpers the core does not call" | [helper | helper <- [0 .. 63], passed helper, helper `notElem` helpersOf core] /= []]
    ++ ["the check did not end" | not (halfStarted half && halfEnded half && word 0x0c `shiftR` 30 == 3)]
    ++ ["the count and the pass bits disagree" | fromIntegral (halfFailures half) /= length (filter (not . passed) (helpersOf core))]
    ++ ["the start tick" | word 0x10 /= startTick]
    ++ ["the probe's outcome" | checkThumb journal /= (if core == Core0 then Just (probe == ProbePasses) else Nothing)]
    ++ ["a passing probe is in the journal word as failed" | probe == ProbePasses, or [value .&. 0xc000 == 0x4000 |
          OrderedWrite (Write at _) (WriteValue value) <- fromMaybe [] (nativeKernel observation >>= observedOrder), at == ga (blockOf core)]]
  where
    -- `0x69cbf4` sets r11 from sp.
    changed = [Sp, Cpsr] ++ [register | core == Core1, register <- [R11, R12]]
    word at = readWordAt (region "block" observation) at
    journal = checkWord (word 0)
    half = checkCore0 journal
    passed helper = testBit (word (if helper < 32 then 4 else 8)) (fromIntegral (helper .&. 31))

-- | The deepest use of the stack below the entry's sp.
depth :: NativeObservation -> Word32
depth observation = maximum (0 : [stackTop - guestWord at | OrderedWrite (Write at _) _ <- fromMaybe [] (nativeKernel observation >>= observedOrder)
  , guestWord at >= stackTop - stackBytes, guestWord at < stackTop])

-- | The address of a code symbol row of @llvm-nm -S@.
codeSymbol :: String -> [Word32]
codeSymbol line = case words line of
  [address, _, kind, _] | kind `elem` ["T", "t"] -> maybe [] pure (parseWord32 address)
  [address, kind, _] | kind `elem` ["T", "t"] -> maybe [] pure (parseWord32 address)
  _ -> []

main :: IO ()
main = do
  args <- getArgs
  (runner, stock, helperDir, prefix, checkSymbols, work, result) <- case args of
    [r, a, b, i, h, p, s, w, o] -> pure (r, [i, a, b], h, p, s, w, o)
    _ -> die "usage: witness-check-oracle RUNNER LOADER_A LOADER_B IMAGE_4 HELPER_DIR CHECK_PREFIX CHECK_SYMBOLS WORK RESULT"
  stockBytes <- mapM B.readFile stock
  contracts <- forM (zip images ["contract.json", "loader-a.json", "loader-b.json"]) $ \(image, name) ->
    B.readFile (helperDir </> name) >>= either die pure . parseContract image
  let runsOf variant image = forM (Helpers.runs image) $ \run -> do
        bytes <- B.readFile (helperDir </> (imageName image ++ variant ++ "-" ++ runName run ++ ".bin"))
        unless (B.length bytes == extentBytes (runExtent run)) (die (imageName image ++ " run " ++ runName run ++ " does not span its extent"))
        pure (extentStart (runExtent run), bytes)
  owned <- mapM (runsOf "") images
  mutants <- mapM (runsOf "-mutants") images
  symbols <- concat <$> forM images (\image -> concatMap codeSymbol . lines <$> readFile (helperDir </> (imageName image ++ ".symbols")))
  checks <- forM runFiles (\(name, at) -> (,) at <$> B.readFile (prefix ++ "-" ++ name ++ ".bin"))
  checked <- concatMap codeSymbol . lines <$> readFile checkSymbols
  let stocks = [Code (imageBase image) bytes | (image, bytes) <- zip images stockBytes]
      helperSpans = concatMap contractHelpers contracts
      seeded helper = [(extentStart extent, B.take (extentBytes extent) (B.drop (fromIntegral (extentStart extent - at)) bytes))
        | extent <- helperExtents helper, (at, bytes) <- concat mutants, at <= extentStart extent, extentEnd extent <= at + fromIntegral (B.length bytes)]
      inputs = Inputs
        { stockCode = stocks
        , ownedCode = [Code base (foldl (install base) bytes pieces) | (Code base bytes, pieces) <- zip stocks owned]
        , mutantPieces = zip [1 ..] (map seeded helperSpans)
        , ownedStarts = filter (/= signedCore) symbols ++ [0x43604, 0x43614, 0xd3604, 0xd3614]
        , checkStarts = checked
        , checkPieces = checks }
      rows = [Row core role ProbePasses | core <- [minBound .. maxBound], role <- [Stock, Owned] ++ map Mutant (helpersOf core) ++ pathFaults core] ++ [Row Core0 Owned ItIgnored]
      specs = map (spec inputs) rows
  unless (length helperSpans == 41 && all (not . null . snd) (mutantPieces inputs)) (die "the contracts do not name 41 helpers with seeded bodies")
  createDirectoryIfMissing True work
  batch <- writeBatch (work </> "check") specs
  observed <- map snd <$> loadObservedBatch runner batch
  unless (length observed == length rows) (die "a run is missing")
  let verdicts = [(caseId s, verdict s row o, o) | (s, row, o) <- zip3 specs rows observed]
      failed = [name | (name, _ : _, _) <- verdicts]
  mapM_ (\(name, failures, _) -> putStrLn (name ++ ": " ++ if null failures then "holds" else show failures)) verdicts
  createDirectoryIfMissing True result
  L.writeFile (result </> "results.json") (L.fromStrict (encodeCanonical (object
    [ "holds" .= null failed
    , "rows" .= [ object ["row" .= name, "failures" .= failures, "instructions" .= show (instructionCount (nativeInstructions o)), "stack_bytes" .= depth o]
                | (name, failures, o) <- verdicts ] ])))
  unless (null failed) exitFailure
