{-# LANGUAGE OverloadedStrings #-}

-- | Runs every call on the stock helpers and on the owned ones, and each helper's seeded mutant on that helper's
-- calls. Options: --runner --contract --image4 --loader --symbols --owned-RUN --mutant-RUN --results, and --helper
-- to run one helper.
module Main (main) where

import Control.Exception (evaluate)
import Control.Monad (forM, forM_, unless)
import Data.Aeson (Value, encode, object, (.=))
import Data.Bits (shiftL, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as L
import Data.List (sort)
import qualified Data.Map.Strict as M
import Data.Word (Word32, Word64)
import Emulation.CachedNativeBatch (cachedObservedBatch, defaultNativeCacheRoot)
import Emulation.NativeObservation
import Emulation.OwnedCase
import Emulation.Sha256 (sha256, sha256Hex)
import FujiAF.Host (failH)
import Replacement.RuntimeHelpers.Cases
import Replacement.RuntimeHelpers.Contract
import Replacement.RuntimeHelpers.CopyRoutine (CopyAccess (..), CopyRoutine (..), copyLength, copyStart, copySteps, decodedAccesses, installedCopy, ownedCopy, stockCopy)
import Replacement.RuntimeHelpers.LongDivide (LongDivide (..), divideLength, divideStart, installedDivide)
import Replacement.RuntimeHelpers.Cost (Cost (..))
import System.Directory (createDirectoryIfMissing, makeAbsolute, removeDirectoryRecursive)
import System.Environment (getArgs)
import System.Exit (exitFailure)
import System.FilePath (takeDirectory, (</>))
import System.IO (BufferMode (LineBuffering), hSetBuffering, stdout)

-- | Code as a case maps it, with the addresses a call may enter.
data Code = Code {codeRegions :: [(Extent, B.ByteString)], codeEntries :: [Word32]}

stackBase, stackTop, exitAddress, trapEntry :: Word32
stackBase = 0x00300000
stackTop = stackBase + 0x400
exitAddress = 0x01000200
trapEntry = 0x43614

image4Extents, loaderExtents :: [Extent]
image4Extents = [Extent 0x721b04 0x7223e4, Extent 0x722954 0x722abc, Extent 0x89aa90 0x89abd8, Extent 0x89be8c 0x89c960]
loaderExtents = [Extent 0x43604 0x43620, Extent 0x4d978 0x4da8c]

loaderEntries, stockInternalEntries :: [Word32]
loaderEntries = [0x43604, 0x43614, 0x4d978, 0x4da6c]
stockInternalEntries = [signedCoreEntry, 0x89aba8, 0x89bf0c, 0x89bf50, 0x89bf90, 0x89bf94, 0x89c484, 0x89c918]

-- | Called by the remainder form and fallen into by the plain divide, whose cases do not declare it.
signedCoreEntry :: Word32
signedCoreEntry = 0x89aa98

divideEntry, decimalEntry :: Word32
divideEntry = 0x89aa90
decimalEntry = 0x722218

main :: IO ()
main = do
  hSetBuffering stdout LineBuffering
  arguments <- getArgs
  let option name = required arguments name
      file name = option name >>= B.readFile
  runner <- option "--runner" >>= makeAbsolute
  contract <- either failH pure . parseContract =<< file "--contract"
  image4 <- file "--image4"
  loader <- file "--loader"
  symbols <- lines <$> (option "--symbols" >>= readFile)
  owned <- forM runs (\run -> (,) run <$> file ("--owned-" ++ runName run))
  mutant <- forM runs (\run -> (,) run <$> file ("--mutant-" ++ runName run))
  resultsPath <- option "--results"
  unless (hexDigest image4 == contractImage4 contract) (failH "image 4 is not the pinned X-M1 1.50 image")
  let stockCopyBytes = sliceOf image4Base image4 (Extent copyStart (copyStart + fromIntegral copyLength))
  unless (installedCopy stockCopyBytes == Right stockCopy && decodedAccesses stockCopyBytes == (copyLoads stockCopy, copyStores stockCopy))
    (failH "stock's byte copy differs from its declaration")
  unless (installedDivide (sliceOf image4Base image4 (Extent divideStart (divideStart + fromIntegral divideLength))) == Right StockDivide)
    (failH "stock's 64-bit divide differs from its declaration")
  unless (hexDigest loader == "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882") (failH "loader A is not the pinned X-M1 1.50 loader")
  forM_ (owned ++ mutant) $ \(run, bytes) ->
    unless (B.length bytes == extentBytes (runExtent run)) (failH ("linked run " ++ runName run ++ " does not span its extents"))
  let chosen = case [name | ("--helper", name) <- zip arguments (drop 1 arguments)] of
        [] -> contractHelpers contract
        names -> [helper | helper <- contractHelpers contract, helperSymbol helper `elem` names]
      entries = map helperEntry (contractHelpers contract)
      ownedEntries = [address | line <- symbols, Just address <- [codeSymbol line]]
      patched pieces = either failH pure (overlay image4Base image4 pieces)
      code helper image starts =
        let entry = helperEntry helper
         in Code
              ([(extent, sliceOf image4Base image extent) | extent@(Extent low high) <- image4Extents, low <= entry && entry < high]
                ++ [(extent, sliceOf 0x40000 loader extent) | entry == decimalEntry || entry >= divideEntry, extent <- loaderExtents])
              (loaderEntries ++ [start | start <- starts, not (entry == divideEntry && start == signedCoreEntry)])
      ownedPieces = [(extentStart (runExtent run), bytes) | (run, bytes) <- owned]
      mutantPieces helper =
        [ (extentStart extent, sliceOf (extentStart (runExtent run)) bytes extent)
        | extent <- helperExtents helper, (run, bytes) <- mutant
        , extentStart (runExtent run) <= extentStart extent, extentEnd extent <= extentEnd (runExtent run) ]
      byHelper = M.fromListWith (flip (++)) [(callHelper call, [call]) | call <- calls]
      directory = takeDirectory resultsPath </> "batches"
  ownedImage <- patched ownedPieces
  createDirectoryIfMissing True defaultNativeCacheRoot
  rows <- forM chosen $ \helper -> do
    let name = helperSymbol helper
        cases = zip [0 :: Int ..] (M.findWithDefault [] name byHelper)
    unless (not (null cases)) (failH ("no calls for " ++ name))
    mutantImage <- patched (ownedPieces ++ mutantPieces helper)
    let roles = [("stock", image4, entries ++ stockInternalEntries), ("owned", ownedImage, ownedEntries), ("mutant", mutantImage, ownedEntries)]
    outcomes <- concat <$> forM (chunks 400 cases) (\some -> do
      observed <- forM roles $ \(role, image, starts) -> observe runner (directory </> role) (code helper image starts) (helperEntry helper) some
      judged <- case observed of
        [stock, subject, seeded] -> forM (zip some (zip3 stock subject seeded)) $ \((index, call), (s, o, m)) ->
          evaluated (Outcome index call (judge helper call s o ++ costErrors call s o ++ stepErrors call s o) (not (null (judge helper call s m))) (measure s) (measure o))
        _ -> failH "a role is missing"
      removeDirectoryRecursive directory
      pure judged)
    let failures = [outcome | outcome <- outcomes, not (null (outcomeErrors outcome))]
        refused = length (filter outcomeRefused outcomes)
        stocks = map outcomeStock outcomes
        subjects = map outcomeOwned outcomes
        both f = pair (f stocks) (f subjects)
        depth = maximum . map measureDepth
        counts = map measureCount
    putStrLn (unwords [name, show (length cases), "calls,", show (length failures), "failed, mutant refused on", show refused])
    forM_ (take 6 failures) $ \outcome ->
      putStrLn ("  " ++ show (outcomeIndex outcome) ++ " " ++ unwords (map hexWord32 (callArguments (outcomeCall outcome))) ++ ": " ++ unwords (outcomeErrors outcome))
    pure
      ( null failures && refused > 0
      , object
          [ "helper" .= name
          , "calls" .= length cases
          , "failed" .= length failures
          , "mutant_refused" .= refused
          , "stack" .= both depth
          , "instructions_least" .= both (minimum . counts)
          , "instructions_most" .= both (maximum . counts)
          , "instructions_total" .= both (sum . counts)
          , "formula_checked" .= length [() | (_, Call {callCost = Just _}) <- cases]
          , "slower_calls" .= length [() | (s, o) <- zip (counts stocks) (counts subjects), o * 100 > s * 105]
          ]
      )
  L.writeFile resultsPath
    ( encode
        ( object
            [ "schema" .= (1 :: Int)
            , "image4_sha256" .= hexDigest image4
            , "owned_runs" .= [object ["run" .= runName run, "sha256" .= hexDigest bytes] | (run, bytes) <- owned]
            , "helpers" .= map snd rows
            , "passed" .= all fst rows
            ]
        )
    )
  unless (all fst rows) exitFailure

data Measure = Measure {measureCount :: !Word64, measureDepth :: !Word32}

data Outcome = Outcome
  { outcomeIndex :: !Int
  , outcomeCall :: Call
  , outcomeErrors :: [String]
  , outcomeRefused :: !Bool
  , outcomeStock :: !Measure
  , outcomeOwned :: !Measure
  }

measure :: NativeObservation -> Measure
measure observation = Measure (instructionCount (nativeInstructions observation)) (stackDepth observation)

-- | Releases the observations an outcome was judged from.
evaluated :: Outcome -> IO Outcome
evaluated outcome = do
  _ <- evaluate (length (concat (outcomeErrors outcome)))
  evaluate outcome

pair :: Show a => a -> a -> Value
pair stock owned = object ["stock" .= show stock, "owned" .= show owned]

hexDigest :: B.ByteString -> String
hexDigest = sha256Hex . sha256

sliceOf :: Word32 -> B.ByteString -> Extent -> B.ByteString
sliceOf base image extent = B.take (extentBytes extent) (B.drop (fromIntegral (extentStart extent - base)) image)

-- | The address of a code symbol row of @llvm-nm -S@.
codeSymbol :: String -> Maybe Word32
codeSymbol line = case words line of
  [address, _, kind, _] | kind `elem` ["T", "t"] -> parseWord32 address
  [address, kind, _] | kind `elem` ["T", "t"] -> parseWord32 address
  _ -> Nothing

observe :: FilePath -> FilePath -> Code -> Word32 -> [(Int, Call)] -> IO [NativeObservation]
observe runner directory code entry cases = do
  batch <- writeBatch directory (map (specOf code entry) cases)
  (_, observed) <- cachedObservedBatch defaultNativeCacheRoot runner batch
  unless (length observed == length cases) (failH ("missing observations in " ++ batch))
  pure (map snd observed)

chunks :: Int -> [a] -> [[a]]
chunks _ [] = []
chunks count items = let (some, rest) = splitAt count items in some : chunks count rest

specOf :: Code -> Word32 -> (Int, Call) -> CaseSpec
specOf code entry (index, call) =
  CaseSpec
    { caseId = "call-" ++ show index
    , caseProvenance = "X-M1 1.50 image 4 runtime helpers and loader A divides, pinned bytes; synthetic arguments and memory"
    , caseExclusion = "One call on one core. Cache, bus width and interrupt effects are not modelled."
    , caseEntry = address entry
    , caseExit = address exitAddress
    , caseRegions =
        [mkRegion (RegionId ("code-" ++ show n)) (address (extentStart extent)) (extentBytes extent) ReadExecute bytes | (n, (extent, bytes)) <- zip [0 :: Int ..] (codeRegions code)]
          ++ [ mkRegion (RegionId "stack") (address stackBase) 0x400 ReadWrite (B.replicate 0x400 0x1c)
             , mkRegion (RegionId "exit") (address exitAddress) 0x10 ReadExecute (B.replicate 0x10 0)
             , memory ]
    , caseFunctions = concatMap functionsIn (codeRegions code)
    , caseInitial = zip [R0 ..] arguments ++ [(Sp, stackTop), (Lr, exitAddress), (Cpsr, 0x13 .|. (fromIntegral index .&. 15) `shiftL` 28)]
    , caseExpectedStatus = Returned
    , caseExpectedRegisters = [(Sp, stackTop)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Just 0x4003
    , caseKernel = Just KernelCase
        { kernelLimit = plainLimit, kernelStop = trap, kernelTpidrurw = Nothing, kernelCpacr = Nothing, kernelFpexc = Nothing
        , kernelUncompared = [], kernelStackContexts = [], kernelCache = Nothing, kernelProvenanceRows = Just (ProvenanceRows 8192) }
    }
  where
    address = GuestAddress . fromIntegral
    trap
      | or [low <= trapEntry && trapEntry < high | (Extent low high, _) <- codeRegions code] = Just (address trapEntry)
      | otherwise = Nothing
    arguments = take 13 (callArguments call ++ drop (length (callArguments call)) [0xa5a50000 + n | n <- [0 .. 12]])
    pages = ((B.length (callMemory call) + 0xfff) `div` 0x1000) * 0x1000
    memory = case callPages call of
      Dram
        | any (\argument -> argument >= arena .|. uncached && argument < (arena .|. uncached) + fromIntegral pages) (take 2 (callArguments call)) ->
            withUncachedAlias (mkRegion (RegionId "memory") (address arena) pages ReadWrite (callMemory call <> B.replicate (pages - B.length (callMemory call)) 0))
        | otherwise -> mkRegion (RegionId "memory") (address arena) (B.length (callMemory call)) ReadWrite (callMemory call)
      InterruptController -> mkRegion (RegionId "memory") (address 0xfffb3000) (B.length (callMemory call)) Device (callMemory call)
    functionsIn (extent, _) =
      let inside = [a | a <- M.keys (M.fromList [(a, ()) | a <- extentStart extent : codeEntries code]), extentStart extent <= a, a < extentEnd extent]
       in [(address a, b - a) | (a, b) <- zip inside (drop 1 inside ++ [extentEnd extent])]

judge :: Helper -> Call -> NativeObservation -> NativeObservation -> [String]
judge helper call stock owned =
  ["outcome " ++ show (outcome stock) ++ " " ++ show (outcome owned) | outcome stock /= outcome owned]
    ++ [ registerLabel register ++ " " ++ hexWord32 (registerValue stock register) ++ " " ++ hexWord32 (registerValue owned register)
       | register <- [minBound .. maxBound], M.notMember (registerLabel register) (helperRegisters helper)
       , registerValue stock register /= registerValue owned register ]
    ++ ["mode" | registerValue stock Cpsr .&. 0xff /= registerValue owned Cpsr .&. 0xff]
    ++ ["memory" | regionBytesOf stock (RegionId "memory") /= regionBytesOf owned (RegionId "memory")]
    ++ ["stores" | stores stock /= stores owned]
    ++ ["device accesses" | deviceAccesses stock /= deviceAccesses owned]
    ++ ["stack" | stackDepth owned > stackDepth stock]
  where
    outcome observation = runnerStatusLabel (nativeStatus observation)
    stores observation
      | excused = Right (touched observation)
      | otherwise = Left (visibleStores observation)
    excused = case (helperStores helper, callArguments call) of
      (Just "cached-copy-by-words", [to, from, count]) -> (to .|. from) .&. 0xc0000003 == 0 && count >= 8 && count <= 1024
      (Just "decimal-store-order", _) -> True
      _ -> False
    touched observation = M.keys (M.fromList [(place' + n, ()) | (place', bytes, _) <- visibleStores observation, n <- [0 .. bytes - 1]])

-- | Address, width and value of every store outside the stack, in order.
visibleStores :: NativeObservation -> [(Word32, Word32, WriteValue)]
visibleStores observation = [store | store@(place', _, _) <- orderedStores observation, not (onStack place')]

-- | Every load from device pages and every store, in order. The flag marks a load.
deviceAccesses :: NativeObservation -> [(Bool, Word32, Word32, WriteValue)]
deviceAccesses observation = if any isLoad accesses then accesses else []
  where
    isLoad (load, _, _, _) = load
    accesses = concatMap access (orderedEvents observation)
    access event = case event of
      OrderedWrite (Write place' bytes) value | not (onStack (guestWord place')) -> [(False, guestWord place', fromIntegral (writeBytes bytes), value)]
      OrderedDeviceRead (Write place' bytes) value -> [(True, guestWord place', fromIntegral (writeBytes bytes), value)]
      _ -> []

orderedStores :: NativeObservation -> [(Word32, Word32, WriteValue)]
orderedStores observation = [(guestWord place', fromIntegral (writeBytes bytes), value) | OrderedWrite (Write place' bytes) value <- orderedEvents observation]

orderedEvents :: NativeObservation -> [Ordered]
orderedEvents observation = case nativeKernel observation >>= observedOrder of
  Just events -> events
  Nothing -> error "store log is truncated"

onStack :: Word32 -> Bool
onStack place' = place' >= stackBase && place' < stackTop

stackDepth :: NativeObservation -> Word32
stackDepth observation = case sort [place' | (place', _, _) <- orderedStores observation, onStack place'] of
  [] -> 0
  lowest : _ -> stackTop - lowest

-- | Stores of a copy other than its routine's declared steps make.
stepErrors :: Call -> NativeObservation -> NativeObservation -> [String]
stepErrors call stock owned = case (callHelper call, callArguments call) of
  ("xm1_rt_copy_bytes", [to, from, count]) ->
    [ "declared steps of the " ++ role ++ " copy"
    | (role, routine, observation) <- [("stock", stockCopy, stock), ("owned", ownedCopy, owned)]
    , let widths = map (fromIntegral . accessWidth . snd) (copySteps routine to from count)
    , [(place', bytes) | (place', bytes, _) <- visibleStores observation] /= zip (scanl (+) to widths) widths ]
  _ -> []

costErrors :: Call -> NativeObservation -> NativeObservation -> [String]
costErrors call stock owned = case callCost call of
  Nothing -> []
  Just (Cost expectedStock expectedOwned) ->
    [ role ++ " count " ++ show actual ++ " formula " ++ show expected
    | (role, observation, expected) <- [("stock", stock, expectedStock), ("owned", owned, expectedOwned)]
    , let actual = instructionCount (nativeInstructions observation), actual /= fromIntegral expected ]
