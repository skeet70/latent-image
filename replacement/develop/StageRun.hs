{-# LANGUAGE GHC2021 #-}
{-# LANGUAGE OverloadedStrings #-}
-- One stage's cases, run on the stock functions and on the owned ones from the same scenario.
module StageRun (Selection (..), StockFiles (..), runStage, listStages) where

import Control.Exception (SomeException, displayException, evaluate, try)
import Control.Monad (forM, forM_, when)
import qualified ArmElf as E
import AsymmetricInputs (asymmetricVariants)
import CaseEncoding
import Data.Aeson (Value, encode, object, (.=))
import Data.Aeson.Key (fromString)
import qualified BuffersScenarios as Buffers
import Data.Bits ((.&.), (.|.), shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import qualified Data.ByteString.Lazy as BL
import Data.Char (isAsciiLower, isAsciiUpper, isDigit, toLower)
import Data.List (isPrefixOf, nub, transpose)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, isJust)
import qualified Data.Set as S
import Data.Word (Word32)
import Emulation.NativeCase (loadCase)
import qualified Emulation.NativeObservation as N
import Emulation.Sha256 (sha256, sha256Hex)
import FujiAF.Host hiding (sha256)
import GHC.Clock (getMonotonicTime)
import qualified ImagePlanesScenarios as ImagePlanes
import PipelineModel (StageCaseName (..), StagePublication (..), StageScenario (..), StageSymbol (..), stageStockEntry)
import Scenarios hiding (base)
import StageCatalogue (Stage (..), StageCaseView (..), StageImage (..), stages)
import StageMemory
import System.Directory (canonicalizePath, createDirectoryIfMissing, removeDirectoryRecursive)
import System.Exit (ExitCode (..))
import System.FilePath ((</>))

-- Paths of the decomp index and of the stock images.
data StockFiles = StockFiles
  { stockIndex :: FilePath
  , stockKernel0 :: FilePath
  , stockImage4 :: FilePath
  , stockImage5 :: FilePath
  , stockPlain :: FilePath
  }

data Stock = Stock { stockProgram :: Program, stockBundle :: B.ByteString, stockImage5Bytes :: B.ByteString }

-- SHA-256 of the 41,910 range rows at x70view 55436fc85c0560dd252b0410af6f2427fe198cd3.
rangeRowsDigest :: String
rangeRowsDigest = "030a60477d285076575768e7dd4a55dc55eac5645e603e138c4b38d66f331e28"

-- Function extents the index lacks, read from the image: the byte count runs to the next entry.
unindexedFunctions :: [(Word32,Int)]
unindexedFunctions =
  [ (0xea256c,80),(0xea25bc,108),(0xea2628,60),(0xea2664,60),(0xea2890,88),(0xea28e8,24),(0xea2964,44)
  , (0xea2990,40),(0xea29b8,100),(0xea2a1c,108),(0xea2a88,40),(0xea2ab0,76),(0xea2afc,80) ]
kernel0Digest, image4Digest, image5Digest, plainDigest :: String
kernel0Digest = "21366ffff7cebc6176b8a8125bf3a9974835a51070a58ea325f7eed8aabd8882"
image4Digest = "f2e2acab892dafeed85171f6870a411f0a2d5eae10921b86a24630d401dcff16"
image5Digest = "3cd501c07533938ae4d9347616986fd1649005a588c36b5abf05e36ef4fd892a"
plainDigest = "ee211bdaad39005b4f72e3443a76ca194905381a967cab787d6a4ef14e2d889d"

loadStock :: StockFiles -> IO Stock
loadStock files = do
  indexBytes <- BC.unlines . filter ("range\t" `B.isPrefixOf`) . BC.lines <$> B.readFile (stockIndex files)
  ensure (sha256Hex (sha256 indexBytes) == rangeRowsDigest) "decomp index range rows differ from the pinned commit"
  functions <- either failH pure (parseFunctionIndex indexBytes)
  kernel0 <- pinned "kernel0" kernel0Digest (stockKernel0 files)
  image4 <- pinned "image4" image4Digest (stockImage4 files)
  image5 <- pinned "image5" image5Digest (stockImage5 files)
  plain <- pinned "plain" plainDigest (stockPlain files)
  let program = Program StockSide [paged 0x40000 kernel0,paged 0x61c400 image4,paged 0xbf1a00 image5,paged 0x1100000 plain]
        (M.union functions (M.fromList unindexedFunctions)) Nothing
  pure (Stock program (image4 <> image5) image5)
 where
  pinned name digest path = do
    bytes <- B.readFile path
    ensure (sha256Hex (sha256 bytes) == digest) (name ++ " identity differs")
    pure bytes

-- Whole pages, so no page is half image and half RAM.
paged :: Word32 -> B.ByteString -> CodeImage
paged start bytes = CodeImage page (B.replicate before 0 <> bytes <> B.replicate after 0)
 where
  page = ramPage start
  before = fromIntegral (start - page)
  after = (negate (before + B.length bytes)) `mod` 0x1000

-- A stage case returns through the exit observer, so every preserved register, the stack
-- pointer and the published return word are interface results.
stageExpectation :: StageScenario -> Expectation
stageExpectation stage = Expectation N.Returned ([(N.Pc,exit)] ++ preserved ++ [(N.Sp,stackTop)] ++ maybe [] (\value -> [(N.R0,value)]) (stageReturn stage))

-- A stageCodePointers cell holds the side's own publication address, so the pointer patches
-- follow the scenario's own patches and win over them.
stageSpec :: (StagePublication -> Address) -> String -> StageScenario -> CaseSpec
stageSpec entryAddress ident stage = CaseSpec ident (stageArguments stage) (stageInitial stage++stackArguments++pointers) (stageFinal stage++pointers) (stageCalls stage) (stageExpectation stage) provenance False
 where
  -- The fifth argument and later are passed on the stack at the entry stack pointer, as
  -- the stock and owned entries both read them through their frame pointer.
  stackArguments = [word (stackTop+4*fromIntegral (index-4)) value | (index,value) <- zip [0::Int ..] (stageArguments stage),index >= 4]
  pointers = [word (addressWord cell) (addressWord (entryAddress publication)) | (cell,publication) <- stageCodePointers stage]
  provenance = scenarioProvenance ++ "; scenario " ++ caseNameText (stageCaseName stage)
  caseNameText (StageCaseName text) = text

-- The native case id is [a-z][a-z0-9-]{0,63}. Stage names carry scenario parameters, so the
-- id is derived from the name and made unique within the stage; the provenance keeps the name.
stageCaseText :: StageScenario -> String
stageCaseText scenario = case stageCaseName scenario of StageCaseName text -> text

stageCaseIds :: [String] -> [String]
stageCaseIds = go []
 where
  go _ [] = []
  go used (name:rest) = ident : go (ident:used) rest
   where ident = fresh used (bounded 56 (sanitize name)) 1
  fresh :: [String] -> String -> Int -> String
  fresh used base index
    | candidate `notElem` used = candidate
    | otherwise = fresh used base (index+1)
   where candidate = if index == 1 then base else bounded 56 base ++ "-" ++ show index
  bounded limit text
    | length text <= limit = text
    | otherwise = take limit text
  sanitize text = prefix (trim (collapse (map classify text)))
  classify character
    | isAsciiLower character || isDigit character = character
    | isAsciiUpper character = toLower character
    | otherwise = '-'
  collapse ('-':'-':rest) = collapse ('-':rest)
  collapse (character:rest) = character : collapse rest
  collapse [] = []
  trim = dropWhile (== '-') . reverse . dropWhile (== '-') . reverse
  prefix text@(first:_) | isAsciiLower first = text
  prefix text = "case-" ++ text


ownedProgram :: Program -> E.Elf -> IO Program
ownedProgram program elf = do
  image <- foldr place (B.replicate candidateSize 0) <$> traverse loaded [segment | segment <- E.elfSegments elf,E.loadSegment segment,E.segmentMemorySize segment > 0]
  pure (Program OwnedSide (CodeImage candidateBase image : programImages program) (M.union (M.fromList spans) (programFunctions program)) Nothing)
 where
  loaded segment = do
    let start = toInteger (E.segmentAddress segment)
    ensure (start >= toInteger candidateBase && start + toInteger (E.segmentMemorySize segment) <= toInteger candidateBase + toInteger candidateSize) "candidate segment outside its window"
    pure (fromInteger (start - toInteger candidateBase),B.take (fromIntegral (E.segmentFileSize segment)) (B.drop (fromIntegral (E.segmentOffset segment)) (E.elfBytes elf)))
  place (offset,bytes) image = B.take offset image <> bytes <> B.drop (offset + B.length bytes) image
  spans = [(E.symbolValue item,fromIntegral (E.symbolSize item)) | item <- E.elfSymbols elf,E.symbolKind item == E.FunctionSymbol,E.symbolSize item > 0,E.symbolSection item /= E.Undefined]

candidateBase :: Word32
candidateBase = 0x07000000
candidateSize :: Int
candidateSize = 0x200000

inCandidate :: Word32 -> Bool
inCandidate address = address >= candidateBase && address < candidateBase + fromIntegral candidateSize

stackLow, stackHigh :: Word32
stackLow = 0x9a8000
stackHigh = 0x9ac000

-- What one side's run left behind.
data Outcome = Outcome
  { outcomeStatus :: String
  , outcomeProblems :: [String]
  , outcomeFinal :: M.Map Word32 B.ByteString
  , outcomeReturn :: Maybe Word32
  , outcomeEvents :: Value
  , outcomeWrites :: [(Word32,B.ByteString)]
  , outcomeWritesComplete :: Bool
  , outcomeEntered :: [Word32]
  , outcomeAssumed :: [Word32]
  }

-- A case whose script names stock functions we replace cannot stop our run there. Composed, both
-- sides run their own bodies of those functions, and the other scripted services become leaves:
-- code that logs its scripted arguments and returns the scripted value. Every kernel wait returns
-- at once. Device registers hold what was written, and a reset answers at the first read, then in
-- a second run at the fourth, so what is compared is the submissions.
composed :: M.Map Word32 Word32 -> CaseSpec -> CaseSpec
composed published spec = spec
  { specInitial = [Patch (Address leafLog) (B.replicate 0x4000 0)] ++ Buffers.criticalInitial ++ ImagePlanes.priorityInitial 0x123 ++ [word 0x9b6160 irqConfigure,word 0x9b6158 irqEnable,word 0x9b615c irqDisable] ++ specInitial spec
  , specCalls = [current | current <- specCalls spec,let address = addressWord (callAddress current),not (replacedService published address),address `M.notMember` leaves]
  }
 where
  leaves = scriptLeaves published spec

-- Services that run as code on both sides: ours by stage name, and all in development's own range.
replacedService :: M.Map Word32 Word32 -> Word32 -> Bool
replacedService published address = (address >= 0xe40000 && address < 0xeb2000) || address `elem` M.elems published

-- The returned value, and the argument registers the log keeps.
data Leaf = Leaf (Maybe Word32) (Maybe Word32)

-- Kernel table slots 0x160, 0x158 and 0x15c: configure, enable and disable an interrupt. No script
-- names them.
irqConfigure, irqEnable, irqDisable :: Word32
irqConfigure = 0x8f0194
irqEnable = 0x8f0198
irqDisable = 0x8f019c

leafCode, leafLog :: Word32
leafCode = 0x01e00000
leafLog = 0x01e40000

scriptLeaves :: M.Map Word32 Word32 -> CaseSpec -> M.Map Word32 Leaf
scriptLeaves published spec = M.unions [kernel,processor,M.mapMaybe leaf scripts,M.singleton callback (Leaf (Just 0) (Just 7))]
 where
  scripts = M.fromListWith (flip (++)) [(address,[current]) | current <- specCalls spec,let address = addressWord (callAddress current),not (replacedService published address)]
  leaf calls
    | any effects calls || length (nub (map callOutputs calls)) /= 1 = Nothing
    | otherwise = case map callOutputs (take 1 calls) of
        [[]] -> Just (Leaf Nothing (Just mask))
        [[(N.R0,value)]] -> Just (Leaf (Just value) (Just mask))
        _ -> Nothing
   where mask = foldr1 (.&.) [sum [bit' | (bit',register) <- zip [1,2,4,8] [N.R0,N.R1,N.R2,N.R3],register `elem` map fst (callInputs current)] | current <- calls]
  effects (Call _ _ _ stored) = not (null stored)
  effects (ScriptCall _ _ _ loaded stored) = not (null loaded && null stored)
  -- Cache maintenance by range or, at (0, 0), whole; then the interrupt masks, which return the
  -- previous one. The native runner has neither coprocessor 15 nor a writable CPSR.
  processor = M.fromList
    ([(address,Leaf (Just 0) (Just 3)) | address <- [0x4262c,0x42634,0x4263c,0x42644]]
      ++ [(address,Leaf (Just 0) (Just 0)) | address <- [0x42560,0x42574,0x42588]]
      ++ [(address,Leaf (Just 0) (Just 1)) | address <- [0x42568,0x4257c,0x42590]])
  -- The kernel table's entries. The ones that only read kernel state are not logged.
  kernel = M.fromList
    ([(address,Leaf (Just 0) (Just 0)) | address <- [0x8f010c,0x8f018c,0x8f0190]]
      ++ [(address,Leaf (Just 0) (Just mask)) | (address,mask) <- [(0x8f0108,3),(0x8f0110,7),(0x8f0118,3),(0x8f011c,3),(0x8f0120,3),(0x8f0124,1),(0x8f0128,1),(0x8f012c,3),(0x8f0184,1),(irqConfigure,1),(irqEnable,1),(irqDisable,1)]]
      ++ [(0x8f0100,Leaf (Just 0) Nothing),(0x8f0104,Leaf (Just 0x123) Nothing),(0x8f0114,Leaf (Just 0) Nothing),(0x8f0180,Leaf (Just 0x123) (Just 0)),(0x8f0188,Leaf (Just 0x11) (Just 1))])

-- Control registers whose reset is a bit written 0 and then polled until it reads 1: still
-- processor, motion search, crop, filter, warp and copy engine.
resetBits :: M.Map Word32 Word32
resetBits = M.fromList [(0xfff20000,1),(0xfff40000,0x10001),(0xfff43000,1),(0xfff48000,1),(0xfff65000,0x10000),(0xfff6f000,0x10000)]

-- The program with a branch to its leaf at each leaf's address.
withLeaves :: Int -> M.Map Word32 Leaf -> Program -> Program
withLeaves pendingReads leaves program = program
  { programImages = CodeImage leafCode (B.concat [leafBody address leaf | (address,leaf) <- M.toList leaves]) : pages ++ map patchImage (programImages program)
  , programFunctions = M.unions [M.fromList [(address,4) | address <- M.keys leaves],M.fromList [(body,64) | body <- bodies],programFunctions program]
  , programRegisters = Just pendingReads
  }
 where
  bodies = take (M.size leaves) [leafCode,leafCode+64 ..]
  branches = [Patch (Address address) (wordBytes (0xea000000 .|. (((body - address - 8) `shiftR` 2) .&. 0xffffff))) | (address,body) <- zip (M.keys leaves) bodies]
  held image address = address >= imageBase image && address - imageBase image < fromIntegral (B.length (imageBytes image))
  outside = nub [ramPage address | address <- M.keys leaves,not (any (`held` address) (programImages program))]
  pages = [CodeImage page (apply page (B.replicate 0x1000 0) branches) | page <- outside]
  patchImage image
    | any (\(Patch (Address address) _) -> held image address) branches = image { imageBytes = apply (imageBase image) (imageBytes image) branches }
    | otherwise = image

-- Log entries are 20 bytes: the service's address, then its scripted arguments.
leafBody :: Word32 -> Leaf -> B.ByteString
leafBody address (Leaf value logged) = B.concat (map wordBytes (case logged of
  Nothing -> [0xe59f0000,0xe12fff1e,maybe 0 id value] ++ replicate 13 0
  Just mask ->
    [0xe59fc028,0xe52d4004,0xe59c4000,0xe2844014,0xe58c4000,0xe08cc004,0xe59f4014,0xe48c4004
    ,if mask == 0 then 0xe1a00000 else 0xe88c0000 .|. mask,0xe49d4004,maybe 0xe1a00000 (const 0xe59f0008) value,0xe12fff1e
    ,leafLog,address,maybe 0 id value,0]))

unrun :: String -> Outcome
unrun problem = Outcome "refused" [problem] M.empty Nothing (arr []) [] True [] []

-- Pages and functions earlier cases of the entry asked for; undeclared RAM is asked for again.
type Learned = M.Map (Word32,Bool) Mapping

runSide :: FilePath -> FilePath -> Program -> Learned -> Word32 -> CaseSpec -> IO (Outcome,Learned)
runSide runner directory program learned entry spec = do
  createDirectoryIfMissing True directory
  (outcome,mapping) <- go (0::Int) start
  pure (outcome,M.insert key mapping { mappedZero = S.empty } learned)
 where
  key = (entry,programSide program == OwnedSide)
  scripted = S.fromList (map (addressWord . callAddress) (specCalls spec))
  start = case M.lookup key learned of
    Just mapping -> mapping
    Nothing -> emptyMapping { mappedFunctions = branchClosure program 256 scripted [entry] }
  touched = specFinal spec ++ concatMap callPatches (specCalls spec)
  callPatches (Call _ _ _ stored) = stored
  callPatches (ScriptCall _ _ _ loaded stored) = [patch | Absolute patch <- loaded ++ stored]
  declaredPages = [page | Patch (Address address) bytes <- specInitial spec ++ touched,page <- [ramPage address,ramPage address + 0x1000 .. ramPage (address + fromIntegral (B.length bytes) - 1)]]
  fixed = [Segment exit Code (wordBytes 0xeafffffe),Segment stackLow Data (B.replicate (fromIntegral (stackHigh - stackLow)) 0)]
  go turn mapping = do
    let layout = segments program fixed touched (specInitial spec) mapping
        functions = [span' | span'@(address,size) <- declaredFunctions program mapping,not (any (\target -> address <= target && target < address + fromIntegral size) (S.toList scripted))]
    outcome <- try (execute runner directory program entry functions spec layout) :: IO (Either SomeException (Value,Outcome))
    case outcome of
      Left exception -> pure (unrun (takeWhile (/= '\n') (displayException exception)),mapping)
      Right (report,result)
        | outcomeStatus result == "returned" || turn >= 400 -> pure (finished mapping result,mapping)
        | next:_ <- catMaybes [addDemand program declaredPages demand mapping | demand <- demands program report] -> go (turn+1) next
        | otherwise -> pure (finished mapping result { outcomeProblems = stopText program report : outcomeProblems result },mapping)
  finished mapping result = result { outcomeAssumed = S.toAscList (mappedZero mapping) }

lastOf :: [a] -> Maybe a
lastOf values = case reverse values of
  value:_ -> Just value
  [] -> Nothing

wordField :: Value -> String -> Word32
wordField value key = maybe 0 id (N.parseWord32 (str (get value key)))

-- What a stopped run asked for: the called function, or the memory its last access names.
demands :: Program -> Value -> [Demand]
demands program report = case str (get report "status") of
  "memory_guard" | Just access <- lastOf (list (get report "accesses")) -> demanded ("write" `isPrefixOf` map toLower (str (get access "type"))) (wordField access "address")
  "unknown_call" -> left
  "fetch_guard" -> left
  _ -> []
 where
  arrived = wordField (get report "registers") "pc"
  left = case lastOf (list (get report "trace")) of
    Nothing -> []
    Just step ->
      let pc = wordField step "pc"
          instruction = wordField step "instruction"
          register = "r" ++ show (instruction .&. 15)
          links = instruction .&. 0x0f000000 == 0x0b000000
          called = catMaybes [branchTarget pc instruction]
            ++ [wordField (get report "registers") register | instruction .&. 0x0fffffd0 == 0x012fff10 || instruction .&. 0x0ffffff0 == 0x012fff30,instruction .&. 15 < 13]
            ++ [programWord program (pc+4) | instruction == 0xe51ff004]
          -- The index ends some extents at their last call, before the return.
          cut = [DemandJoin (pc-4) pc | arrived == pc]
       in cut ++ map DemandFunction called ++ [DemandJoin pc target | not links,target <- catMaybes [branchTarget pc instruction] ++ [arrived | arrived == pc + 4]] ++ [DemandFunction arrived]

stopText :: Program -> Value -> String
stopText program report = str (get report "status") ++ " " ++ case str (get report "status") of
  "memory_guard" | Just access <- lastOf (list (get report "accesses")) -> str (get access "type") ++ " " ++ hex (wordField access "address")
  "unknown_call" -> "from " ++ place ++ " to " ++ unwords (nub (concatMap demandText (demands program report)))
  _ -> "at " ++ place
 where
  place = maybe "entry" (\step -> hex (wordField step "pc")) (lastOf (list (get report "trace")))
  demandText (DemandFunction address) = [hex address]
  demandText _ = []

execute :: FilePath -> FilePath -> Program -> Word32 -> [(Word32,Int)] -> CaseSpec -> [Segment] -> IO (Value,Outcome)
execute runner directory program entry functions spec layout = do
  let contents = B.concat (map segmentContent layout)
      offsets = scanl (+) 0 (map (B.length . segmentContent) layout)
      resets segment = ["reset" .= object ["mask" .= hex mask,"pending_reads" .= pending] | Just pending <- [programRegisters program],Just mask <- [M.lookup (segmentStart segment) resetBits]]
      regions = [object (resets segment ++ ["id" .= name,"address" .= hex (segmentStart segment),"size" .= B.length (segmentContent segment),"permissions" .= permission segment,"initial" .= object ["artifact" .= ("memory"::String),"offset" .= offset,"length" .= B.length (segmentContent segment)]]) | (name,segment,offset) <- zip3 names layout offsets]
      names = ["m" ++ show index | index <- [0::Int ..]]
      permission segment = case segmentPermission segment of Code -> "rx"; Data -> "rw" :: String
      memory = object ["id" .= ("memory"::String),"path" .= ("memory.bin"::String),"size" .= B.length contents,"sha256" .= sha256Hex (sha256 contents)]
  B.writeFile (directory </> "memory.bin") contents
  BL.writeFile (directory </> "case.json") (encode (caseDocument Resource8 (case programSide program of StockSide -> "stock"; OwnedSide -> "owned") entry functions spec [memory] regions))
  (_,loaded,wire,_) <- loadCase (directory </> "case.json")
  (timed,code,out,err) <- runBounded 20000000 (40*1024*1024) runner [] wire
  ensure (not timed) ("native runner timeout: "++BC.unpack err)
  report <- jsonRead out
  observation <- either (failH . N.renderObservationError) pure (N.observeNative (code :: ExitCode) loaded report)
  let final = M.fromList [(segmentStart segment,bytes) | (name,segment) <- zip names layout,segmentStart segment /= stackLow,Just bytes <- [lookup (N.RegionId name) (N.nativeMemory observation)]]
      expected = expectationRegisters (specExpectation spec)
      problems =
        ["register " ++ N.registerLabel register ++ " " ++ maybe "?" hex actual ++ " expected " ++ hex value | (register,value) <- expected,let actual = M.lookup register (N.nativeRegisters observation),actual /= Just value]
          ++ take 4 [text | segment <- layout,segmentStart segment /= stackLow,Just bytes <- [M.lookup (segmentStart segment) final],text <- take 1 (differences (segmentStart segment) (segmentContent (patched segment)) bytes)]
          ++ ["service events" | get report "events" /= arr (map eventJson (specCalls spec))]
      patched segment = segment { segmentContent = apply (segmentStart segment) (segmentContent segment) (concatMap (clipped segment) (specFinal spec)) }
      status = str (get report "status")
  pure (report,Outcome
    { outcomeStatus = status
    , outcomeProblems = if status == "returned" then problems else []
    , outcomeFinal = M.fromList [(segmentStart segment,bytes) | segment <- layout,segmentPermission segment == Data,Just bytes <- [M.lookup (segmentStart segment) final]]
    , outcomeReturn = M.lookup N.R0 (N.nativeRegisters observation)
    , outcomeEvents = get report "events"
    , outcomeWrites = observedWrites report
    , outcomeWritesComplete = isJust (N.provenanceWrites (N.nativeProvenance observation))
    , outcomeEntered = [wordField row "base" | row <- list (get report "executed"),any (/= '0') (filter isDigit (str (get row "executed"))) || any (`elem` ("abcdef"::String)) (str (get row "executed"))]
    , outcomeAssumed = []
    })

clipped :: Segment -> Patch -> [Patch]
clipped segment (Patch (Address address) bytes)
  | low >= high = []
  | otherwise = [Patch (Address (fromInteger low)) (B.take (fromInteger (high-low)) (B.drop (fromInteger (low - toInteger address)) bytes))]
 where
  low = max (toInteger (segmentStart segment)) (toInteger address)
  high = min (toInteger (segmentStart segment) + toInteger (B.length (segmentContent segment))) (toInteger address + toInteger (B.length bytes))

differences :: Word32 -> B.ByteString -> B.ByteString -> [String]
differences start expected actual
  | expected == actual = []
  | otherwise = ["memory " ++ hex (start + fromIntegral offset) ++ " " ++ bytesHex (slice actual) ++ " expected " ++ bytesHex (slice expected) | offset <- take 1 [index | index <- [0..B.length expected-1],B.index expected index /= B.index actual index],let slice = B.take 4 . B.drop (offset - offset `mod` 4)]

observedWrites :: Value -> [(Word32,B.ByteString)]
observedWrites report = [(address,stored (fromIntegral (num (get row "size"))) (hexValue (str (get row "value")))) | row <- list (get report "memory_provenance"),str (get row "kind") == "write",let address = wordField row "address",not (address >= stackLow && address < stackHigh),not (inCandidate address)]
 where
  stored size value = B.pack [fromInteger (value `shiftR` (8*index)) | index <- [0..size-1 :: Int]]
  hexValue text = foldl (\total digit -> total*16 + toInteger (maybe 0 id (lookup digit (zip "0123456789abcdef" [0::Int ..])))) 0 (drop 2 text) :: Integer

-- A word both sides may store with different values: an owned function's address stands for the
-- stock function it replaces, and any address in the private stack for any other.
canonicalWord :: M.Map Word32 Word32 -> Word32 -> Word32
canonicalWord published value
  | value >= stackLow && value < stackHigh = stackLow
  | otherwise = M.findWithDefault value value published

canonicalBytes :: M.Map Word32 Word32 -> B.ByteString -> B.ByteString
canonicalBytes published bytes = B.concat (go bytes)
 where
  go rest
    | B.length rest < 4 = [rest]
    | value == changed = B.take 4 rest : go (B.drop 4 rest)
    | otherwise = wordBytes changed : go (B.drop 4 rest)
   where
    value = foldr (\byte total -> total*256 + fromIntegral byte) 0 (B.unpack (B.take 4 rest))
    changed = canonicalWord published value

-- Memory both sides own, by page start.
comparable :: M.Map Word32 Word32 -> Outcome -> M.Map Word32 B.ByteString
comparable published outcome = M.fromList [(start,canonicalBytes published bytes) | (start,bytes) <- M.toList (outcomeFinal outcome),not (inCandidate start)]

data Verdict = Passed | OrderDiffers | OrderUnseen | EqualUnpredicted | EqualComposed | Intentional | Different | NotRun deriving (Eq, Ord, Show)

verdictText :: Verdict -> String
verdictText verdict = case verdict of
  Passed -> "passed"
  OrderDiffers -> "passed-write-order-differs"
  OrderUnseen -> "passed-write-log-truncated"
  EqualUnpredicted -> "equal-against-expectation"
  EqualComposed -> "equal-composed"
  Intentional -> "intentional-difference"
  Different -> "different"
  NotRun -> "not-run"

-- The first difference of each page, stock's bytes first. A page one side alone touched is held
-- against what it began with.
unequalMemory :: M.Map Word32 Word32 -> [Patch] -> Program -> M.Map Word32 B.ByteString -> M.Map Word32 B.ByteString -> [String]
unequalMemory published initial program stockPages ownedPages =
  concat [differences start ownedBytes stockBytes | (start,(stockBytes,ownedBytes)) <- M.toList (M.intersectionWith (,) stockPages ownedPages)]
    ++ concat [differences start (began start (B.length bytes)) bytes | (start,bytes) <- M.toList (M.difference stockPages ownedPages)]
    ++ concat [differences start bytes (began start (B.length bytes)) | (start,bytes) <- M.toList (M.difference ownedPages stockPages)]
 where
  began start size = canonicalBytes published (maybe B.empty segmentContent (lastOf (take 1 (segments program [Segment start Data (background start size)] [] initial emptyMapping))))
  background start size = B.concat [if null [() | image <- programImages program,inside image address] then B.singleton 0 else head' [B.take 1 (B.drop (fromIntegral (address - imageBase image)) (imageBytes image)) | image <- programImages program,inside image address] | address <- take size [start..]]
  inside image address = address >= imageBase image && address - imageBase image < fromIntegral (B.length (imageBytes image))
  head' values = case values of value:_ -> value; [] -> B.singleton 0

-- The stubs a composed run called, in order.
leafCalls :: Outcome -> [String]
leafCalls outcome = case M.lookup leafLog (outcomeFinal outcome) of
  Nothing -> []
  Just bytes -> [hex (wordAt bytes offset) | offset <- takeWhile (<= min (fromIntegral (wordAt bytes 0)) (B.length bytes - 4)) [20,40..]]
 where
  wordAt :: B.ByteString -> Int -> Word32
  wordAt bytes offset = foldr (\byte total -> total*256 + fromIntegral byte) 0 (B.unpack (B.take 4 (B.drop offset bytes)))

-- What stock and owned left differently, apart from the expected values.
inequalities :: M.Map Word32 Word32 -> Program -> CaseSpec -> Outcome -> Outcome -> [String]
inequalities published program spec stock' owned
  | outcomeStatus stock' /= "returned" || outcomeStatus owned /= "returned" = []
  | otherwise = ["return " ++ maybe "?" hex (outcomeReturn stock') ++ " and " ++ maybe "?" hex (outcomeReturn owned) | returns,fmap (canonicalWord published) (outcomeReturn stock') /= fmap (canonicalWord published) (outcomeReturn owned)]
      ++ ["service events" | outcomeEvents stock' /= outcomeEvents owned,not (null (outcomeProblems stock' ++ outcomeProblems owned))]
      ++ ["device write order" | outcomeWritesComplete stock',outcomeWritesComplete owned,deviceWrites stock' /= deviceWrites owned]
      ++ unequalMemory published (specInitial spec) program (comparable published stock') (comparable published owned)
 where
  returns = not (null [() | (N.R0,_) <- expectationRegisters (specExpectation spec)])
  deviceWrites outcome = [(address,canonicalBytes published bytes) | (address,bytes) <- outcomeWrites outcome,deviceRegister address]

judge :: M.Map Word32 Word32 -> [String] -> Bool -> Outcome -> Outcome -> Verdict
judge published unequal declaredDifference stock' owned
  | outcomeStatus stock' /= "returned" || outcomeStatus owned /= "returned" = NotRun
  | not (null unequal) = if declaredDifference && null (outcomeProblems owned) then Intentional else Different
  | not (null (outcomeProblems stock') && null (outcomeProblems owned)) = EqualUnpredicted
  | orderSame && outcomeWritesComplete stock' && outcomeWritesComplete owned = Passed
  | outcomeWritesComplete stock' && outcomeWritesComplete owned = OrderDiffers
  | otherwise = OrderUnseen
 where
  orderSame = observed stock' == observed owned
  observed outcome = [(address+index,byte) | (address,bytes) <- outcomeWrites outcome,(index,byte) <- zip [0..] (B.unpack (canonicalBytes published bytes))]

-- Cases whose owned route deliberately differs from stock, by the issue that records why.
intentionalIssue :: Word32 -> String -> Maybe Int
intentionalIssue entry ident
  | entry == 0xe9ac44 = Just 172
  | "image-reduce-pair-owned-outcome-" `isPrefixOf` ident = Just 173
  | otherwise = Nothing

-- The cases to run: the first ones round-robin over the entries, or the listed ids.
data Selection = FirstCases Int | CasesOnly [String]

runStage :: StockFiles -> String -> Selection -> FilePath -> FilePath -> FilePath -> IO Bool
runStage files name selection runnerPath candidatePath output = do
  stock' <- loadStock files
  elf <- either failH pure . E.parseElf =<< B.readFile candidatePath
  let program = stockProgram stock'
  owned <- ownedProgram program elf
  runner <- canonicalizePath runnerPath
  stage <- maybe (failH ("unknown stage: " ++ name)) pure (lookup name [(stageName stage,stage) | stage <- stages])
  build <- maybe (failH ("stage has no executable cases: " ++ name)) pure (stageExecutable stage)
  let image = case stageImage stage of Bundle -> stockBundle stock'; Image5 -> stockImage5Bytes stock'
      ownedSymbols = M.fromList [(E.symbolName item,E.symbolValue item) | item <- E.elfSymbols elf,E.symbolKind item == E.FunctionSymbol,E.symbolSection item /= E.Undefined]
      ownedResolve (StagePublication _ (StageSymbol text)) = Address (M.findWithDefault (error ("owned symbol missing: " ++ text)) text ownedSymbols)
      withVariants cases = cases ++ asymmetricVariants name [current | current <- cases,intentionalIssue (addressWord (stageStockEntry (stagePublication current))) (stageCaseText current) == Nothing]
      stockScenarios = withVariants (build image stageStockEntry)
      ownedScenarios = withVariants (build image ownedResolve)
      indexed = zip3 (stageCaseIds (map stageCaseText stockScenarios)) stockScenarios ownedScenarios
      entryOf current = addressWord (stageStockEntry (stagePublication current))
      selected = case selection of
        FirstCases limit -> take limit (concat (transpose [[row | row@(_,current,_) <- indexed,entryOf current == entry] | entry <- nub (map entryOf stockScenarios)]))
        CasesOnly idents -> [row | row@(ident,_,_) <- indexed,ident `elem` idents]
  ensure (length stockScenarios == length ownedScenarios) "stage case count differs between sides"
  -- A scenario whose generator fails publishes nothing.
  published <- fmap M.unions $ forM [scenario | current <- stages,Just make <- [stageExecutable current],scenario <- make (case stageImage current of Bundle -> stockBundle stock'; Image5 -> stockImage5Bytes stock') stageStockEntry] $ \scenario -> do
    pairs <- try (evaluate (M.fromList [(owner,addressWord (stageStockEntry publication)) | publication@(StagePublication _ (StageSymbol text)) <- stagePublication scenario : map snd (stageCodePointers scenario),Just owner <- [M.lookup text ownedSymbols]])) :: IO (Either SomeException (M.Map Word32 Word32))
    pure (either (const M.empty) id pairs)
  createDirectoryIfMissing True output
  started <- getMonotonicTime
  receipts <- walk M.empty selected $ \learned (ident,stockScenario,ownedScenario) -> do
    prepared <- try (do
      let stockSpec = stageSpec stageStockEntry ident stockScenario
          ownedSpec = stageSpec ownedResolve ident ownedScenario
      _ <- evaluate (sum [B.length bytes + fromIntegral address | Patch (Address address) bytes <- specInitial stockSpec ++ specFinal stockSpec ++ specInitial ownedSpec ++ specFinal ownedSpec])
      ownedEntry <- evaluate (addressWord (ownedResolve (stagePublication ownedScenario)))
      ensure (fmap fst (functionHolding program (entryOf stockScenario)) == Just (entryOf stockScenario)) ("no function starts at " ++ hex (entryOf stockScenario))
      pure (stockSpec,ownedSpec,ownedEntry)) :: IO (Either SomeException (CaseSpec,CaseSpec,Word32))
    case prepared of
      Left exception -> pure (learned,(NotRun,object ["id" .= ident,"status" .= ("not-generated"::String),"problems" .= [takeWhile (/= '\n') (displayException exception)]]))
      Right (stockSpec,ownedSpec,ownedEntry) -> do
        let issue = intentionalIssue (entryOf stockScenario) ident
            both suffix stockSide ownedSide (stockCase,ownedCase) known = do
              (stockRun,afterStock) <- runSide runner (output </> ident </> "stock" ++ suffix) stockSide known (entryOf stockScenario) stockCase
              (ownedRun,afterOwned) <- runSide runner (output </> ident </> "owned" ++ suffix) ownedSide afterStock ownedEntry ownedCase
              pure (stockRun,ownedRun,inequalities published stockSide stockCase stockRun ownedRun,afterOwned)
            leaves = scriptLeaves published stockSpec
            leafAddress address = address `M.member` leaves || (address >= leafCode && address < leafLog)
        (stockAlone,ownedAlone,unequalAlone,afterAlone) <- both "" program owned (stockSpec,ownedSpec) learned
        let alone = judge published unequalAlone (isJust issue) stockAlone ownedAlone
        (verdict,stockOutcome,ownedOutcome,unequal,afterCase) <- if alone /= NotRun then pure (alone,stockAlone,ownedAlone,unequalAlone,afterAlone) else do
          let answering pending known = do
                (stockRun,ownedRun,unequalRun,afterRun) <- both ("-composed-" ++ show pending) (withLeaves pending leaves program) (withLeaves pending leaves owned) (composed published stockSpec,composed published ownedSpec) known
                let judged = case judge published unequalRun (isJust issue) stockRun ownedRun of
                      verdict' | verdict' `elem` [Passed,OrderDiffers,OrderUnseen,EqualUnpredicted] -> EqualComposed
                               | otherwise -> verdict'
                pure (judged,stockRun,ownedRun,unequalRun,afterRun)
          early@(judgedEarly,earlyStock,_,_,afterEarly) <- answering 0 afterAlone
          let meetsReset = any ((`M.member` resetBits) . fst) (outcomeWrites earlyStock)
          (judged,stockRun,ownedRun,unequalRun,afterRun) <- if judgedEarly == EqualComposed && meetsReset then answering 3 afterEarly else pure early
          let alonePart outcome run = run { outcomeProblems = map ("composed: "++) (outcomeProblems run) ++ outcomeProblems outcome }
          pure (judged,alonePart stockAlone stockRun,alonePart ownedAlone ownedRun,unequalRun,afterRun)
        let retained = [hex address | address <- outcomeEntered ownedOutcome,not (inCandidate address),not (leafAddress address)]
        when (verdict `elem` [Passed,OrderDiffers,OrderUnseen,EqualUnpredicted,EqualComposed]) $ removeDirectoryRecursive (output </> ident)
        kept afterCase verdict (object
          ["id" .= ident,"status" .= verdictText verdict,"entry_stock" .= hex (entryOf stockScenario),"issue" .= issue
          ,"problems" .= (map ("stock: "++) (outcomeProblems stockOutcome) ++ map ("owned: "++) (outcomeProblems ownedOutcome))
          ,"unequal" .= take 6 unequal
          ,"stub_calls" .= [leafCalls outcome | verdict == Different,outcome <- [stockOutcome,ownedOutcome]]
          ,"stock_functions" .= map hex (filter (not . leafAddress) (outcomeEntered stockOutcome)),"owned_calls_stock" .= retained
          ,"assumed_zero_pages" .= map hex (outcomeAssumed stockOutcome)])
  finished <- getMonotonicTime
  let count verdict = length [() | (current,_) <- receipts,current == verdict]
      ran = length receipts - count NotRun
      summary = ["stage" .= name,"declared_cases" .= length stockScenarios,"selected_cases" .= length selected,"ran" .= ran
        ,"verdicts" .= object [fromString (verdictText verdict) .= count verdict | verdict <- [Passed,OrderDiffers,OrderUnseen,EqualUnpredicted,EqualComposed,Intentional,Different,NotRun]]
        ,"seconds" .= (finished-started)]
  BL.writeFile (output </> "results.json") (encode (object (("cases" .= map snd receipts) : summary)))
  BL.putStr (encode (object summary) <> "\n")
  pure (count Different == 0 && count NotRun == 0 && count EqualUnpredicted == 0)
 where
  -- An unforced receipt holds both sides' whole reports.
  kept state' verdict receipt = evaluate (BL.length (encode receipt)) >> pure (state',(verdict,receipt))
  walk _ [] _ = pure []
  walk state' (current:rest) action = do
    (next,result) <- action state' current
    (result :) <$> walk next rest action

-- One line per stage, with the reasons its cases cannot run, then every case with its entry.
listStages :: StockFiles -> IO ()
listStages files = do
  stock' <- loadStock files
  totals <- forM stages $ \stage -> do
    let cases = stageViews stage (case stageImage stage of Bundle -> stockBundle stock'; Image5 -> stockImage5Bytes stock') stageStockEntry
        executable = isJust (stageExecutable stage)
    rows <- forM cases $ \current -> do
      outcome <- try (evaluate (length (caseName current) + length (caseCalls current)) >> pure (caseEntry current)) :: IO (Either SomeException Word32)
      pure (caseEntry current,either (const False) (const True) outcome)
    let unindexed = length [() | (entry,_) <- rows,fmap fst (functionHolding (stockProgram stock') entry) /= Just entry]
        ungenerated = length [() | (_,False) <- rows]
    putStrLn ("stage " ++ stageName stage ++ " cases " ++ show (length rows) ++ " runner " ++ (if executable then "yes" else "no") ++ " unindexed-entry " ++ show unindexed ++ " not-generated " ++ show ungenerated)
    forM_ (zip cases rows) $ \(current,(entry,generated)) -> when generated (putStrLn ("  case " ++ caseName current ++ " entry " ++ hex entry ++ " calls " ++ unwords (map hex (caseCalls current))))
    let published = nub [(addressWord (stageStockEntry publication),ours) | Just make <- [stageExecutable stage],scenario <- make (case stageImage stage of Bundle -> stockBundle stock'; Image5 -> stockImage5Bytes stock') stageStockEntry,let publication@(StagePublication _ (StageSymbol ours)) = stagePublication scenario]
    forM_ published $ \(entry,ours) -> putStrLn ("  published " ++ hex entry ++ " " ++ ours)
    pure (length rows,if executable then length rows - unindexed - ungenerated else 0)
  putStrLn ("total stages " ++ show (length stages) ++ " cases " ++ show (sum (map fst totals)) ++ " runnable " ++ show (sum (map snd totals)))
