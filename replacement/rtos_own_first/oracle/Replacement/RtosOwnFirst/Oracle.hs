{-# LANGUAGE OverloadedStrings #-}

-- | Native cases of the 17 own-first RTOS slots (#156): the case grid, the per-domain memory layout,
-- the bodies under test, the batch runs and the per-case comparison.
module Replacement.RtosOwnFirst.Oracle
  ( Slot (..)
  , slots
  , slotOffset
  , slotTag
  , DataWords (..)
  , dataWords
  , EntryMode (..)
  , EntryState (..)
  , entryCpsr
  , entryStates
  , flagMask
  , TaskChoice (..)
  , taskChoices
  , recordBytes
  , Row (..)
  , CallerStack (..)
  , CallSequence (..)
  , caseGrid
  , xorshift
  , stream
  , contextValues
  , dispatchValues
  , flagBytes
  , argumentValues
  , identityValues
  , bufferPointer
  , stackPointer
  , Body (..)
  , OwnedDomain (..)
  , ownedDomain
  , stockBody
  , aggregateDomain
  , stagedDomain
  , counterPageBase
  , counterDeltas
  , counterCheck
  , ownedBody
  , replaceEntry
  , slotEntry
  , caseSpec
  , callerAddress
  , traceAddress
  , counterPageId
  , passengerTickId
  , WriteEvent (..)
  , Run (..)
  , Difference (..)
  , DifferenceKind (..)
  , differenceKind
  , differenceText
  , compareRuns
  , comparedRegions
  , controlMask
  , runOf
  , reportWrites
  , CaseKey (..)
  , runSlot
  , runRows
  , runRowsWith
  , loadBatchRuns
  , observedRun
  , sampleKeys
  , Outcome (..)
  , outcomeOf
  , statusCounts
  , allReturned
  ) where

import Control.Exception (evaluate)
import Control.Monad (forM, unless)
import Data.Aeson (Value, eitherDecodeStrict')
import Data.Bits (shiftL, shiftR, testBit, xor, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (find, isPrefixOf, nub, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isNothing, mapMaybe)
import Data.Word (Word32, Word64, Word8)
import qualified Emulation.NativeObservation as N
import Emulation.NativeObservation (Register (..), RegionId (..), RunnerStatus (..))
import Emulation.OwnedCase (CaseId (..), CaseRegion, CaseSpec (..), KernelCase (..), Permission (..), loadObservedBatch, mkRegion, plainLimit, withUncachedAlias, word32le, writeBatch)
import FujiAF.Host (get, list, num, str)
import qualified FujiAF.FirstStage as F
import Numeric (readHex, showHex)
import Replacement.RtosOwnFirst.Artifact (LinkedDomain (..), StageError (..), ownedExtents)
import qualified Replacement.RtosOwnFirst.Assembly as A
import Replacement.RtosOwnFirst.Regions
import qualified Replacement.RtosPlatform.Aggregate as Agg
import qualified Replacement.RtosPlatform.Union as U
import System.FilePath ((</>))

data Slot = S60 | Sfc | S100 | S128 | S12c | S130 | S134 | S138 | S13c | S148 | S14c | S150 | S154 | S164 | S168 | S16c | S1618
  deriving (Eq, Ord, Show, Enum, Bounded)

slots :: [Slot]
slots = [minBound .. maxBound]

slotOffset :: Slot -> SlotOffset
slotOffset slot = SlotOffset $ case slot of
  S60 -> 0x60
  Sfc -> 0xfc
  S100 -> 0x100
  S128 -> 0x128
  S12c -> 0x12c
  S130 -> 0x130
  S134 -> 0x134
  S138 -> 0x138
  S13c -> 0x13c
  S148 -> 0x148
  S14c -> 0x14c
  S150 -> 0x150
  S154 -> 0x154
  S164 -> 0x164
  S168 -> 0x168
  S16c -> 0x16c
  S1618 -> 0x1618

-- | As @s16c@.
slotTag :: Slot -> String
slotTag slot = case slotOffset slot of SlotOffset offset -> 's' : showHex offset ""

-- | Stock data words of one loader, at their stock addresses.
data DataWords = DataWords
  { wordContext :: Word32
  , wordCurrentTask :: Word32
  , wordDispatch :: Word32
  , wordTimerBase :: Word32
  , wordTimeOffset :: Word32
  , -- | Task record 0; records are 56 bytes.
    wordTaskTable :: Word32
  }
  deriving (Eq, Show)

dataWords :: Domain -> DataWords
dataWords domain = case domain of
  DomainA -> DataWords 0x400545a4 0x40054760 0x40054764 0x4005476c 0x40054774 0x4005ff0c
  DomainB -> DataWords 0x400e4564 0x400e4720 0x400e4724 0x400e472c 0x400e4734 0x400efecc

-- | The stock +0x1618 helper.
helperExtent :: Domain -> Extent
helperExtent domain = case domain of
  DomainA -> Extent (GuestAddress 0x427b8) (GuestAddress 0x427d4)
  DomainB -> Extent (GuestAddress 0xd27b8) (GuestAddress 0xd27d4)

data EntryMode = Supervisor | System deriving (Eq, Ord, Show, Enum, Bounded)

data EntryState = EntryState
  { entryMode :: EntryMode
  , entryIrqMasked :: Bool
  , entryFiqMasked :: Bool
  , -- | NZCVQ and GE bits.
    entryFlags :: Word32
  }
  deriving (Eq, Show)

entryCpsr :: EntryState -> Word32
entryCpsr (EntryState mode irq fiq flags) =
  (flags .&. flagMask) .|. (if irq then 0x80 else 0) .|. (if fiq then 0x40 else 0) .|. case mode of
    Supervisor -> 0x13
    System -> 0x1f

flagMask :: Word32
flagMask = 0xf80f0000

flagPatterns :: [Word32]
flagPatterns = [0, 0xf80f0000, 0x60050000]

entryStates :: [EntryState]
entryStates = [EntryState mode irq fiq flags | mode <- [minBound .. maxBound], irq <- [False, True], fiq <- [False, True], flags <- flagPatterns]

-- | The current-task word: null, or a byte offset from task record 0.
data TaskChoice = NullTask | TaskAt Int deriving (Eq, Show)

recordBytes :: Int
recordBytes = 56

-- | T[0], T[59], T[119], base+4, base+8, base-56 and base+24, whose (T-base)>>3 is 3.
taskChoices :: [TaskChoice]
taskChoices = NullTask : map TaskAt [0, 59 * recordBytes, 119 * recordBytes, 4, 8, -recordBytes, 24]

taskAddress :: DataWords -> TaskChoice -> Word32
taskAddress words' choice = case choice of
  NullTask -> 0
  TaskAt offset -> fromIntegral (toInteger (wordTaskTable words') + toInteger offset)

contextValues, dispatchValues :: [Word32]
contextValues = [0, 1, 2, 0x80000000, 0xffffffff]
dispatchValues = contextValues

flagBytes :: [Word8]
flagBytes = [0, 4, 0xfb, 0xff]

-- | +0x168's r0, the last drawn from the xorshift stream.
argumentValues :: [Word32]
argumentValues = [0, 0x80, 0x7f, 0xffffffff, xorshift 0x1f123bb5]

-- | +0x1618's CP14 c2 value, the last drawn from the xorshift stream.
identityValues :: [Word32]
identityValues = [0x4003, 0x8003, 0x4002, 0x14003, 0, xorshift 0x2b8f6e01]

data CallerStack = OrdinaryStack | CoreOneIrqStack deriving (Eq, Show)

data CallSequence = SingleCall | SaveRestoreSave | NestedSaveRestore deriving (Eq, Show)

data Row = Row
  { rowEntry :: EntryState
  , rowContext :: Word32
  , rowDispatch :: Word32
  , rowTask :: TaskChoice
  , rowFlagByte :: Word8
  , rowTimerBase :: Word32
  , rowTimeOffset :: Word32
  , rowR0 :: Word32
  , rowIdentity :: Maybe Word32
  , rowStack :: CallerStack
  , rowCalls :: CallSequence
  }
  deriving (Eq, Show)

xorshift :: Word32 -> Word32
xorshift x0 =
  let x1 = x0 `xor` (x0 `shiftL` 13)
      x2 = x1 `xor` (x1 `shiftR` 17)
   in x2 `xor` (x2 `shiftL` 5)

stream :: Word32 -> [Word32]
stream seed = drop 1 (iterate xorshift seed)

randomRowsPerSlot :: Int
randomRowsPerSlot = 64

-- | The dimensions a slot's structured rows sweep; the rest hold their first value.
data Sweep = Sweep
  { sweepContext :: [Word32]
  , sweepDispatch :: [Word32]
  , sweepTask :: [TaskChoice]
  , sweepByte :: [Word8]
  , sweepR0 :: [Word32]
  , sweepIdentity :: [Maybe Word32]
  }

sweep :: Slot -> Sweep
sweep slot = case slot of
  S60 -> base {sweepTask = taskChoices, sweepByte = flagBytes}
  Sfc -> contexts
  S100 -> contexts
  S128 -> contextsAndTasks
  S12c -> contextsAndTasks
  S16c -> contextsAndTasks
  S130 -> contexts
  S134 -> contexts
  S138 -> contexts
  S13c -> contexts
  S148 -> contexts
  S14c -> base
  S150 -> base {sweepDispatch = dispatchValues}
  S154 -> contexts {sweepDispatch = dispatchValues}
  S164 -> base
  S168 -> base {sweepR0 = argumentValues}
  S1618 -> base {sweepIdentity = map Just identityValues}
  where
    base = Sweep [0] [1] [TaskAt 0] [0] [bufferPointer] [Nothing]
    contexts = base {sweepContext = contextValues}
    contextsAndTasks = contexts {sweepTask = taskChoices}

pick :: [a] -> Word32 -> a
pick values word = values !! fromIntegral (word `mod` fromIntegral (length values))

-- | Every entry state crossed with the slot's sweep, then 64 xorshift rows; timer base and time
-- offset come from a per-slot xorshift stream.
caseGrid :: Slot -> [Row]
caseGrid slot = zipWith timed (pairs (stream (0x2545f491 + index))) (structured ++ coreOne ++ sequences ++ drawn)
  where
    index = fromIntegral (fromEnum slot)
    Sweep contexts dispatches tasks bytes arguments identities = sweep slot
    structured =
      [ Row entry context dispatch task byte 0 0 argument identity OrdinaryStack SingleCall
      | entry <- entryStates
      , context <- contexts
      , dispatch <- dispatches
      , task <- tasks
      , byte <- bytes
      , argument <- arguments
      , identity <- identities
      ]
    coreOne =
      [ row {rowIdentity = Just identity, rowStack = CoreOneIrqStack}
      | row <- structured
      , identity <- [0x8003, 0x4003]
      ]
    sequences =
      [ row {rowCalls = calls}
      | slot == S164
      , row <- structured ++ coreOne
      , calls <- [SaveRestoreSave, NestedSaveRestore]
      ]
    drawn = take randomRowsPerSlot (map draw (chunks 10 (stream (0x6c8e9cf5 `xor` (index `shiftL` 8)))))
    draw ws = case ws of
      [w0, w1, w2, w3, w4, w5, w6, w7, w8, w9] ->
        Row
          (EntryState (pick [minBound .. maxBound] w0) (testBit w1 0) (testBit w1 1) (w2 .&. flagMask))
          (pick (contextValues ++ [w3]) w4)
          (pick (dispatchValues ++ [w5]) w6)
          (pick taskChoices w7)
          (fromIntegral w8)
          0
          0
          (if slot == S168 then w9 else bufferPointer)
          (if slot == S1618 then Just (pick (identityValues ++ [w9]) w8) else Nothing)
          OrdinaryStack
          SingleCall
      _ -> error "unreachable chunk"
    timed (timerBase, timeOffset) row = row {rowTimerBase = timerBase, rowTimeOffset = timeOffset}
    pairs (a : b : rest) = (a, b) : pairs rest
    pairs _ = []

-- | A fixed sample of the slot's structured rows: the first row of three entry states, then the
-- first row holding each grid value with I clear, dispatch-enabled values also with I set, and
-- every current-task and T+0xe byte pair.
sampleKeys :: Slot -> [CaseKey]
sampleKeys slot = nub [key | predicate <- predicates, Just key <- [firstWhere predicate]]
  where
    grid = caseGrid slot
    structured = take (length grid - randomRowsPerSlot) (zip (map CaseKey [0 ..]) grid)
    firstWhere predicate = fst <$> find (predicate . snd) structured
    masked = entryIrqMasked . rowEntry
    onEntry predicate = predicate . rowEntry
    predicates =
      [ onEntry (\e -> entryMode e == Supervisor && not (entryIrqMasked e) && not (entryFiqMasked e) && entryFlags e == 0)
      , masked
      , onEntry (\e -> entryMode e == System && entryFiqMasked e && entryFlags e /= 0)
      ]
        ++ [\row -> not (masked row) && rowContext row == value | value <- contextValues]
        ++ [\row -> masked row == irq && rowDispatch row == value | value <- dispatchValues, irq <- [False, True]]
        ++ [\row -> not (masked row) && rowTask row == task && rowFlagByte row == byte | task <- taskChoices, byte <- flagBytes]
        ++ [\row -> not (masked row) && rowR0 row == value | value <- argumentValues]
        ++ [\row -> not (masked row) && rowIdentity row == Just value | value <- identityValues]
        ++ [\row -> rowStack row == CoreOneIrqStack && rowIdentity row == Just identity && entryMode (rowEntry row) == mode && entryIrqMasked (rowEntry row) == irq | identity <- [0x8003, 0x4003], mode <- [Supervisor, System], irq <- [False, True]]
        ++ [\row -> rowCalls row == calls && rowStack row == stack | calls <- [SaveRestoreSave, NestedSaveRestore], stack <- [OrdinaryStack, CoreOneIrqStack]]

chunks :: Int -> [a] -> [[a]]
chunks size items = case splitAt size items of
  (chunk, rest) | length chunk == size -> chunk : chunks size rest
  _ -> []

bufferBase, bufferBytes, bufferPointer, bufferSentinel :: Word32
bufferBase = 0x0096b400
bufferBytes = 16
bufferPointer = bufferBase + 4
bufferSentinel = 0xc0dec0de

stackPointer, stackTop, exitAddress :: Word32
stackPointer = 0x009597f0
stackTop = 0x00959800
exitAddress = 0x00958f00

callerSp :: CallerStack -> Word32
callerSp OrdinaryStack = stackPointer
callerSp CoreOneIrqStack = 0x70001ff0

traceId :: RegionId
traceId = RegionId "call-trace"

traceAddress, callerAddress :: Word32
traceAddress = 0x0096b500
callerAddress = 0x00959000

-- | Words between the current-task word and the time-offset word that no slot names.
unnamedWord :: Word32
unnamedWord = 0x0badf00d

wordsBytes :: Int
wordsBytes = 0x18

tasksBytes :: Int
tasksBytes = 121 * recordBytes

-- | The task-table windows the grid's T values reach, as byte offsets from record 0: records -1 to
-- 1, record 59 and record 119.
taskWindows :: [(RegionId, Int, Int)]
taskWindows =
  [ (RegionId "tasks-low", -recordBytes, 2 * recordBytes)
  , (RegionId "tasks-59", 59 * recordBytes, recordBytes)
  , (RegionId "tasks-119", 119 * recordBytes, recordBytes)
  ]

windowBase :: DataWords -> Int -> Word32
windowBase words' offset = fromIntegral (toInteger (wordTaskTable words') + toInteger offset)

contextId, wordsId, bufferId, stackId, callerFrameId, exitId :: RegionId
contextId = RegionId "context"
wordsId = RegionId "words"
bufferId = RegionId "buffer"
stackId = RegionId "stack"
callerFrameId = RegionId "caller-frame"
exitId = RegionId "exit"

-- | The data regions and the caller frame; the stack below entry sp is scratch.
comparedRegions :: Domain -> [(RegionId, Word32, Int)]
comparedRegions domain = comparedRegionsAt domain stackPointer

comparedRegionsAt :: Domain -> Word32 -> [(RegionId, Word32, Int)]
comparedRegionsAt domain incomingSp =
  [ (contextId, wordContext words', 4)
  , (wordsId, wordCurrentTask words', wordsBytes)
  ]
    ++ [(ident, windowBase words' offset, size) | (ident, offset, size) <- taskWindows]
    ++ [ (bufferId, bufferBase, fromIntegral bufferBytes)
       , (callerFrameId, incomingSp, fromIntegral (stackTop - stackPointer))
       , (traceId, traceAddress, 64)
       ]
  where
    words' = dataWords domain

wordsImage :: DataWords -> Row -> B.ByteString
wordsImage words' row = B.concat [word32le (valueAt (wordCurrentTask words' + offset)) | offset <- [0, 4 .. fromIntegral wordsBytes - 4]]
  where
    valueAt address
      | address == wordCurrentTask words' = taskAddress words' (rowTask row)
      | address == wordDispatch words' = rowDispatch row
      | address == wordTimerBase words' = rowTimerBase row
      | address == wordTimeOffset words' = rowTimeOffset row
      | otherwise = unnamedWord

-- | One task window's bytes: 'tasksBackground', with the row's T+0xe byte when it lies in the window.
taskWindowImage :: Row -> Int -> Int -> B.ByteString
taskWindowImage row offset size = case rowTask row of
  TaskAt task
    | at >= 0 && at < size -> B.take at window <> B.singleton (rowFlagByte row) <> B.drop (at + 1) window
    where
      at = task + 0xe - offset
  _ -> window
  where
    window = B.take size (B.drop (offset + recordBytes) tasksBackground)

-- | xorshift bytes with no zero byte, from record -1.
tasksBackground :: B.ByteString
tasksBackground = B.pack (take tasksBytes [if byte == 0 then 0x5a else byte | word <- stream 0x9e3779b9, let byte = fromIntegral (word `shiftR` 24) :: Word8])

callerFrameImage :: B.ByteString
callerFrameImage = B.concat [word32le (0xca11e500 + n) | n <- [0 .. (stackTop - stackPointer) `div` 4 - 1]]

-- | Executable regions, as (base, bytes), and declared functions, as (start, size).
data Body = Body
  { bodyEntry :: Word32
  , bodyCode :: [(Word32, B.ByteString)]
  , bodyFunctions :: [(Word32, Word32)]
  , -- | A staged K6 comparison: the counter page is mapped zeroed with its uncached alias, every case is a kernel
    -- case, and a row naming no CP14 identity reads 0x4003.
    bodyCounterPage :: Maybe Word32
  }
  deriving (Eq, Show)

-- | One domain's region table and installed owned extents.
data OwnedDomain = OwnedDomain
  { ownedDomainId :: Domain
  , ownedTable :: DomainTable
  , ownedFill :: Word32
  , ownedRegions :: [(Region, B.ByteString)]
  , ownedPlacement :: Maybe (M.Map SlotOffset (Word32, Word32), (Word32, Word32))
  , ownedImage :: Maybe (Word32, B.ByteString)
  , ownedAggregate :: Maybe Body
  }

ownedDomain :: Word32 -> Domain -> DomainTable -> LinkedDomain -> Either StageError OwnedDomain
ownedDomain fill domain table linked = do
  symbols <- either (const (Left (SymbolsUnparsed domain))) Right (F.parseSymbols (linkedSymbols linked))
  let rows = domainExtents table
      byName name = case [symbol | symbol <- symbols, F.symbolName symbol == name] of
        [symbol] -> Right symbol
        _ -> Left (SymbolMissing domain (SymbolName name))
      symbolNameOf region = let SymbolName text = regionSymbol region in text
  placed <- forM rows $ \region -> do
    symbol <- byName (symbolNameOf region)
    pure (region, F.symbolAddress symbol, F.symbolSize symbol)
  if and [address == regionEntryWord region | (region, address, _) <- placed]
    then (\regions -> OwnedDomain domain table fill regions Nothing Nothing Nothing) <$> ownedExtents fill domain table linked
    else do
      let base = minimum [F.symbolAddress symbol | symbol <- symbols, F.symbolSize symbol > 0, F.symbolAddress symbol >= loaderBase]
          image = linkedBin linked
          slice address size = B.take (fromIntegral size) (B.drop (fromIntegral (address - base)) image)
      bodySymbol <- byName (let SymbolName text = bodySymbol (tableBody table) in text)
      let bodyPlacement = (F.symbolAddress bodySymbol, F.symbolSize bodySymbol)
      installed <- forM placed $ \(region, address, size) -> (,) region <$> pure (slice address size)
      pure OwnedDomain
        { ownedDomainId = domain
        , ownedTable = table
        , ownedFill = fill
        , ownedRegions = installed
        , ownedPlacement = Just (M.fromList [(regionSlot region, (address, size)) | (region, address, size) <- placed], bodyPlacement)
        , ownedImage = Just (base, image)
        , ownedAggregate = Nothing
        }
  where
    loaderBase = case domain of DomainA -> 0x40000; DomainB -> 0xd0000
    regionEntryWord region = let GuestAddress value = regionEntry region in value

aggregateDomain :: Word32 -> Domain -> DomainTable -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> B.ByteString -> Either String OwnedDomain
aggregateDomain fill domain table stock binary symbolBytes placementBytes carrierBytes = do
  union <- either (Left . show) Right (U.parseUnion carrierBytes)
  symbols <- Agg.parseAggregateSymbols symbolBytes
  placements <- Agg.parsePlacements placementBytes
  unless (not (null symbols) && not (null placements)) (Left "aggregate symbols and placements must be nonempty")
  let dm = U.domainMap union domain
      carriers = [Agg.SectionPlacement start (end - start) ".carrier"
        | carrier <- U.mapCarriers dm
        , let Extent (GuestAddress start) (GuestAddress end) = U.carrierExtent carrier]
      GuestAddress loaderBase = domainLoaderBase domain
      symbolSpans = [(Agg.symbolAddress symbol, Agg.symbolSize symbol) | symbol <- symbols, Agg.symbolSize symbol > 0]
      executable = [placement | placement <- placements, Agg.placementBytes placement > 0, ".text" `isPrefixOf` Agg.placementSection placement]
      fixed symbol = any (\entry ->
        let GuestAddress address = U.entryAddress entry
         in Agg.symbolName symbol == U.entryVeneer entry
              && Agg.symbolAddress symbol == address && Agg.symbolSize symbol == 4) (U.mapEntries dm)
      placementFits placement = any (\(Extent (GuestAddress start) (GuestAddress end)) ->
        start <= Agg.placementAddress placement
          && toInteger (Agg.placementAddress placement) + toInteger (Agg.placementBytes placement) <= toInteger end) (U.runs dm)
      covered (address, size) = any (\placement ->
        Agg.placementAddress placement <= address
          && toInteger address + toInteger size <= toInteger (Agg.placementAddress placement) + toInteger (Agg.placementBytes placement)) executable
  unless (B.length stock == domainLoaderSize domain) (Left "loader size")
  unless (not (null carriers)) (Left "aggregate has no declared carriers")
  unless (all (\carrier -> Agg.placementAddress carrier >= loaderBase
      && toInteger (Agg.placementAddress carrier) + toInteger (Agg.placementBytes carrier)
        <= toInteger loaderBase + toInteger (B.length stock)) carriers)
    (Left "aggregate carrier is outside loader")
  let base = minimum (map Agg.placementAddress carriers)
      image = Agg.AggregateImage base binary
  unless (all placementFits placements) (Left "aggregate placement is outside packed carrier space")
  unless (all (\symbol -> Agg.symbolSize symbol == 0 || fixed symbol || covered (Agg.symbolAddress symbol, Agg.symbolSize symbol)) symbols)
    (Left "aggregate function is outside placement metadata and declared fixed ABI entries")
  mapM_ (\(address, size) -> Agg.sliceAggregate image address size) symbolSpans
  entries <- mapM (slotEntry table) slots
  unless (all (\entry -> any (\(address, size) -> address == entry && size > 0) symbolSpans) entries)
    (Left "aggregate symbols omit a public own-first entry")
  let top = maximum [toInteger (Agg.placementAddress carrier) + toInteger (Agg.placementBytes carrier) | carrier <- carriers]
  unless (top == toInteger base + toInteger (B.length binary)) (Left "aggregate binary and complete carrier extent differ")
  installed <- Agg.installPlacements loaderBase stock image carriers
  retained <- mapM (stockBody domain table stock) slots
  let allocations = carriers ++ placements
      overlaps (address, size) placement =
        toInteger address < toInteger (Agg.placementAddress placement) + toInteger (Agg.placementBytes placement)
          && toInteger (Agg.placementAddress placement) < toInteger address + toInteger size
      retainedSpans = filter (\span' -> not (any (overlaps span') allocations)) (nub (concatMap bodyFunctions retained))
      textSpans = [(Agg.placementAddress placement, Agg.placementBytes placement) | placement <- executable]
      functions = foldr merge [] (sortOn fst (retainedSpans ++ symbolSpans ++ textSpans))
      merge (address, size) ((next, nextSize) : rest)
        | address + size > next = merge (address, max (address + size) (next + nextSize) - address) rest
      merge span' rest = span' : rest
      body = Body loaderBase [(loaderBase, installed)] functions Nothing
  pure (OwnedDomain domain table fill [] Nothing Nothing (Just body))

-- | The 4 KiB page holding `own_first_progress` (0xb20100), mapped at its plain and uncached-alias views.
counterPageBase :: Word32
counterPageBase = 0x00b20000

counterPageId :: RegionId
counterPageId = RegionId "own-first-page"

-- | A staged K6 loader A (from 0x40000) as one executable region. Its functions are the own-first extents, the stock
-- core-identity leaf, the global-lock roots and helpers and K2's retired run holding the counting wrappers.
stagedDomain :: Word32 -> DomainTable -> B.ByteString -> Either String OwnedDomain
stagedDomain fill table loader = do
  unless (B.length loader == domainLoaderSize DomainA) (Left "staged loader A size")
  let own = map (extentBounds . regionExtent) (domainExtents table)
      fixed = [(0x411d0, 0x412bc), extentBounds (helperExtent DomainA), (0x412cc, 0x412e8), (0x412e8, 0x41304), (0x41304, 0x41320)
              , (0x427d4, 0x427fc), (0x427fc, 0x42828), (0x42828, 0x42830), passenger]
      functions = [(start, end - start) | (start, end) <- sortOn fst (own ++ fixed)]
  pure (OwnedDomain DomainA table fill [] Nothing Nothing (Just (Body 0x40000 [(0x40000, loader)] functions (Just counterPageBase))))

-- | The Core1Regions passenger over K6 (core1-regions-a.ld), which every identity but core 0's enters from `0x411d0`.
passenger :: (Word32, Word32)
passenger = (0x48ffc, 0x49308)

-- | What the passenger reads on a call that is not due: the tick cell at 0 and its page's `DUE` ahead of it. It must
-- return 1 and store nothing. Its sampling passes have their own oracle.
passengerRegions :: [CaseRegion]
passengerRegions =
  [ placeRegion passengerTickId 0x400c0800 4 ReadOnly (word32le 0)
  , placeRegion (RegionId "core1-regions-page") 0x40a5afc0 0x130 ReadOnly (B.concat [word32le (if offset == 0x120 then 0x1000 else 0) | offset <- [0, 4 .. 0x12c :: Int]])
  ]

passengerTickId :: RegionId
passengerTickId = RegionId "tick-cell"

-- | Page offsets, from 'counterPageBase', and the counts a K6 body adds there on core 0 for one row: `+0x1618`
-- 0x108, `+0x148` 0x10c (also each `+0x16c` call's own `+0x148` call) and `+0x16c` 0x110.
counterDeltas :: Slot -> CallSequence -> [(Int, Word32)]
counterDeltas slot _ = case slot of
  S1618 -> [(0x108, 1)]
  S148 -> [(0x10c, 1)]
  S16c -> [(0x10c, 1), (0x110, 1)]
  _ -> []

-- | Why a returned staged run's counter page differs from 'counterDeltas' on identity 0x4003, or why another
-- identity's run wrote the page at all.
counterCheck :: Slot -> Row -> Run -> Maybe String
counterCheck slot row run
  | runStatus run /= Returned = Nothing
  | otherwise = case runCounterPage run of
      Nothing -> Just "counter page not observed"
      Just page
        | primary && page /= expected -> Just ("counter page " ++ show (words' page) ++ ", expected " ++ show (words' expected))
        | not primary && runCounterWrites run /= 0 -> Just (show (runCounterWrites run) ++ " counter page writes on identity " ++ N.hexWord32 identity)
        | not primary && B.any (/= 0) page -> Just "counter page changed on another identity"
        | otherwise -> Nothing
  where
    identity = fromMaybe 0x4003 (rowIdentity row)
    primary = identity == 0x4003
    expected = B.concat [word32le (fromMaybe 0 (lookup offset (counterDeltas slot (rowCalls row)))) | offset <- [0, 4 .. 0xffc]]
    words' bytes = [(offset, value) | offset <- [0x108, 0x10c, 0x110 :: Int], let value = word32At bytes offset, value /= 0]
    word32At bytes offset = sum [fromIntegral (B.index bytes (offset + i)) `shiftL` (8 * i) | i <- [0 .. 3]] :: Word32

regionOf :: DomainTable -> Slot -> Either String Region
regionOf table slot = maybe (Left ("no region for " ++ slotTag slot)) Right (find ((== slotOffset slot) . regionSlot) (domainExtents table))

slotEntry :: DomainTable -> Slot -> Either String Word32
slotEntry table slot = (\region -> case regionEntry region of GuestAddress address -> address) <$> regionOf table slot

-- | The slot's own region, then the regions it reaches: +0x16c calls +0x148 and +0x128, and the
-- owned +0x1618 entry branches to its body in +0x12c's region.
ownedReach :: DomainTable -> Slot -> [SlotOffset]
ownedReach table slot = case slot of
  S16c -> [slotOffset S16c, slotOffset S148, slotOffset S128]
  S164 -> [slotOffset S164, slotOffset S168]
  S1618 -> [slotOffset S1618, bodyHost (tableBody table)]
  _ -> [slotOffset slot]

extentBounds :: Extent -> (Word32, Word32)
extentBounds (Extent (GuestAddress start) (GuestAddress end)) = (start, end)

stockBody :: Domain -> DomainTable -> B.ByteString -> Slot -> Either String Body
stockBody domain table loader slot = do
  own <- regionOf table slot
  extras <- case slot of
    S16c -> mapM (fmap regionExtent . regionOf table) [S148, S128]
    S164 -> mapM (fmap regionExtent . regionOf table) [S168]
    S1618 -> Right [helperExtent domain]
    _ -> Right []
  let extents = regionExtent own : extras
      GuestAddress base = domainLoaderBase domain
      slice (start, end) = B.take (fromIntegral (end - start)) (B.drop (fromIntegral (start - base)) loader)
      bounds = map extentBounds extents
  unless (B.length loader == domainLoaderSize domain) (Left "loader size")
  pure (Body (fst (extentBounds (regionExtent own))) [(start, slice (start, end)) | (start, end) <- bounds] [(start, end - start) | (start, end) <- bounds] Nothing)

ownedBody :: OwnedDomain -> Slot -> Either String Body
ownedBody owned slot | Just body <- ownedAggregate owned = do
  entry <- slotEntry (ownedTable owned) slot
  pure body {bodyEntry = entry}
ownedBody owned slot = do
  let table = ownedTable owned
      placementOf region = case ownedPlacement owned of
        Nothing -> let (start, end) = extentBounds (regionExtent region) in (start, end - start)
        Just (placements, _) -> maybe (regionStart region, fromIntegral (extentBytes (regionExtent region))) id (M.lookup (regionSlot region) placements)
      regionStart region = let GuestAddress value = extentStart (regionExtent region) in value
      placementOfRegion region = placementOf region
  entry <- slotEntry table slot
  mapped <- forM (ownedReach table slot) $ \offset ->
    maybe (Left "owned region missing") Right (find ((== offset) . regionSlot . fst) (ownedRegions owned))
  let functions (region, _) = [placementOfRegion region]
      bodyExtras = case ownedImage owned of
        Nothing -> []
        Just (base, image) ->
          [ (entry, sliceImage base image entry 4) ]
          ++ [ (address, sliceImage base image address size)
             | (address, size) <- [bodyPlacement | Just (_, bodyPlacement) <- [ownedPlacement owned]], slot == S1618
             ]
      sliceImage :: Word32 -> B.ByteString -> Word32 -> Word32 -> B.ByteString
      sliceImage base image address size = B.take (fromIntegral size) (B.drop (fromIntegral (address - base)) image)
      extraFunctions = case ownedPlacement owned of
        Just (_, (address, size)) | slot == S1618 -> [(address, size)]
        _ -> []
  pure (Body entry (map (\(region, bytes) -> (fst (placementOfRegion region), bytes)) mapped ++ bodyExtras) (concatMap functions mapped ++ extraFunctions ++ [(entry, 4) | ownedImage owned /= Nothing]) Nothing)

-- | The body with the function at its entry rewritten as @code@ followed by fill words.
replaceEntry :: Word32 -> [Word32] -> Body -> Either String Body
replaceEntry fill code body = do
  let entry = bodyEntry body
  size <- maybe (Left "entry is not a declared function") Right (lookup entry (bodyFunctions body))
  unless (4 * length code <= fromIntegral size) (Left ("code of " ++ show (length code) ++ " words exceeds the " ++ show size ++ "-byte function"))
  let replacement = B.concat (map word32le (code ++ replicate (fromIntegral size `div` 4 - length code) fill))
      rewrite (base, bytes)
        | base <= entry && entry < base + fromIntegral (B.length bytes) =
            let at = fromIntegral (entry - base) in (base, B.take at bytes <> replacement <> B.drop (at + B.length replacement) bytes)
        | otherwise = (base, bytes)
  pure body {bodyCode = map rewrite (bodyCode body)}

sentinel :: Register -> Word32
sentinel register = 0xa5a50000 + fromIntegral (fromEnum register)

placeRegion :: RegionId -> Word32 -> Int -> Permission -> B.ByteString -> CaseRegion
placeRegion ident address = mkRegion ident (N.GuestAddress (fromIntegral address))

callerStub :: Domain -> Body -> CallSequence -> B.ByteString
callerStub domain body calls = B.concat . map word32le . either error id $ A.assembleAt callerAddress items
  where
    save = bodyEntry body
    restore = case domain of DomainA -> 0x41164; DomainB -> 0xd1164
    capture index =
      A.loadAddress A.r2 traceAddress
        ++ [A.str A.r0 A.r2 (index * 8), A.mrs A.r3, A.str A.r3 A.r2 (index * 8 + 4)]
    call address index = [A.branchLink address] ++ capture index
    chain = call save 0 ++ call restore 1 ++ call save 2
    nested =
      call save 0 ++ [A.str A.r0 A.sp 0]
        ++ call save 1 ++ call restore 2
        ++ [A.ldr A.r0 A.sp 0] ++ call restore 3
    items = [A.push [A.lr], A.subI A.sp A.sp 4]
      ++ (case calls of SaveRestoreSave -> chain; NestedSaveRestore -> nested; SingleCall -> [])
      ++ [A.addI A.sp A.sp 4, A.pop [A.pc]]

caseSpec :: Domain -> Body -> String -> Slot -> Row -> CaseSpec
caseSpec domain body label slot row =
  CaseSpec
    { caseId = label
    , caseProvenance = "X-M1 1.50 loader " ++ domainLabel domain ++ " RTOS slot +0x" ++ drop 1 (slotTag slot) ++ " over the own-first oracle data layout"
    , caseExclusion = "SVC/SYS calls only; IRQ-mode entry is not admitted by the native runner; flat stack backing does not model private TCM"
    , caseEntry = N.GuestAddress (fromIntegral (if rowCalls row == SingleCall then bodyEntry body else callerAddress))
    , caseExit = N.GuestAddress (fromIntegral exitAddress)
    , caseRegions =
        [placeRegion (RegionId ("code-" ++ show n)) base (B.length bytes) ReadExecute bytes | (n, (base, bytes)) <- zip [0 :: Int ..] (bodyCode body)]
          ++ [ placeRegion contextId (wordContext words') 4 ReadWrite (word32le (rowContext row))
             , placeRegion wordsId (wordCurrentTask words') wordsBytes ReadWrite (wordsImage words' row)
             ]
          ++ [placeRegion ident (windowBase words' offset) size ReadWrite (taskWindowImage row offset size) | (ident, offset, size) <- taskWindows]
          ++ [ placeRegion bufferId bufferBase (fromIntegral bufferBytes) ReadWrite (B.concat (replicate (fromIntegral bufferBytes `div` 4) (word32le bufferSentinel)))
             , placeRegion stackId (incomingSp - 0x100) 0x100 ReadWrite (B.replicate 0x100 0)
             , placeRegion callerFrameId incomingSp (B.length callerFrameImage) ReadWrite callerFrameImage
             , placeRegion traceId traceAddress 64 ReadWrite (B.replicate 64 0)
             , placeRegion exitId exitAddress 4 ReadExecute (word32le 0xe12fff1e)
             ]
          ++ [placeRegion (RegionId "caller") callerAddress (B.length stub) ReadExecute stub | rowCalls row /= SingleCall]
          ++ [withUncachedAlias (placeRegion counterPageId page 0x1000 ReadWrite (B.replicate 0x1000 0)) | Just page <- [bodyCounterPage body]]
          ++ concat [passengerRegions | Just _ <- [bodyCounterPage body]]
    , caseFunctions = [(N.GuestAddress (fromIntegral start), size) | (start, size) <- bodyFunctions body]
        ++ [(N.GuestAddress (fromIntegral callerAddress), fromIntegral (B.length stub)) | rowCalls row /= SingleCall]
    , caseInitial =
        (R0, rowR0 row)
          : [(register, sentinel register) | register <- [R1 .. R12]]
          ++ [(Sp, incomingSp), (Lr, exitAddress), (Cpsr, entryCpsr (rowEntry row))]
    , caseExpectedStatus = Returned
    , caseExpectedRegisters = [(R4, sentinel R4)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = case bodyCounterPage body of
        Just _ -> Just (fromMaybe 0x4003 (rowIdentity row))
        Nothing -> rowIdentity row
    , caseKernel = (\_ -> KernelCase plainLimit Nothing Nothing Nothing Nothing [] [] Nothing Nothing) <$> bodyCounterPage body
    }
  where
    words' = dataWords domain
    incomingSp = callerSp (rowStack row)
    stub = callerStub domain body (rowCalls row)

data WriteEvent = WriteEvent
  { eventAddress :: !Word32
  , eventWidth :: !Int
  , eventValue :: !Word64
  }
  deriving (Eq, Show)

-- | The compared part of one observation; 'runWrites' is Nothing when the provenance log was truncated.
data Run = Run
  { runStatus :: !RunnerStatus
  , runRegisters :: ![(Register, Word32)]
  , runControl :: !Word32
  , runMemory :: ![(RegionId, B.ByteString)]
  , runWrites :: !(Maybe [WriteEvent])
  , runInstructions :: !Word64
  , -- | The counter page's final bytes and the logged writes into either of its views, when the case mapped it.
    runCounterPage :: !(Maybe B.ByteString)
  , runCounterWrites :: !Int
  }
  deriving (Eq, Show)

comparedRegisters :: [Register]
comparedRegisters = [R0, R4, R5, R6, R7, R8, R9, R10, R11, Sp]

-- | CPSR mode, T, F, I and A.
controlMask :: Word32
controlMask = 0x1ff

data Difference
  = StatusDiffers RunnerStatus RunnerStatus
  | RegisterDiffers Register Word32 Word32
  | ControlDiffers Word32 Word32
  | MemoryDiffers RegionId
  | WritesDiffer
  | ReferenceTruncated
  | SubjectTruncated
  deriving (Eq, Show)

-- | The part of a difference a reduction preserves: its kind, not the compared values.
data DifferenceKind
  = StatusKind
  | RegisterKind Register
  | ControlKind
  | MemoryKind RegionId
  | WritesKind
  | ReferenceTruncatedKind
  | SubjectTruncatedKind
  deriving (Eq, Ord, Show)

differenceKind :: Difference -> DifferenceKind
differenceKind difference = case difference of
  StatusDiffers {} -> StatusKind
  RegisterDiffers register _ _ -> RegisterKind register
  ControlDiffers {} -> ControlKind
  MemoryDiffers ident -> MemoryKind ident
  WritesDiffer -> WritesKind
  ReferenceTruncated -> ReferenceTruncatedKind
  SubjectTruncated -> SubjectTruncatedKind

hex32 :: Word32 -> String
hex32 = N.hexWord32

differenceText :: Difference -> String
differenceText difference = case difference of
  StatusDiffers expected actual -> "status " ++ N.runnerStatusLabel actual ++ ", expected " ++ N.runnerStatusLabel expected
  RegisterDiffers register expected actual -> N.registerLabel register ++ " " ++ hex32 actual ++ ", expected " ++ hex32 expected
  ControlDiffers expected actual -> "cpsr mode/T/F/I/A " ++ hex32 actual ++ ", expected " ++ hex32 expected
  MemoryDiffers ident -> "final bytes of " ++ regionName ident
  WritesDiffer -> "ordered write log"
  ReferenceTruncated -> "reference provenance truncated"
  SubjectTruncated -> "subject provenance truncated"

compareRuns :: Run -> Run -> [Difference]
compareRuns reference subject =
  [StatusDiffers (runStatus reference) (runStatus subject) | runStatus reference /= runStatus subject]
    ++ [ RegisterDiffers register expected actual
       | (register, expected) <- runRegisters reference
       , Just actual <- [lookup register (runRegisters subject)]
       , actual /= expected
       ]
    ++ [ControlDiffers (runControl reference) (runControl subject) | runControl reference /= runControl subject]
    ++ [MemoryDiffers ident | (ident, bytes) <- runMemory reference, lookup ident (runMemory subject) /= Just bytes]
    ++ [ReferenceTruncated | isNothing (runWrites reference)]
    ++ [SubjectTruncated | isNothing (runWrites subject)]
    ++ [WritesDiffer | Just expected <- [runWrites reference], Just actual <- [runWrites subject], expected /= actual]

-- | The write events of a case report's @runner.memory_provenance@, in order.
reportWrites :: Value -> Either String [WriteEvent]
reportWrites report = do
  entries <- mapM entry (list (get (get report "runner") "memory_provenance"))
  pure [event | Just event <- entries]
  where
    entry value = case str (get value "kind") of
      "read" -> Right Nothing
      "write" -> do
        address <- hexField value "address"
        width <- case num (get value "size") of
          size | size >= 1 && size <= 8 -> Right (fromInteger size)
          _ -> Left "provenance size"
        written <- hexField value "value"
        Right (Just (WriteEvent (fromIntegral address) width written))
      other -> Left ("provenance kind " ++ other)
    hexField :: Value -> String -> Either String Word64
    hexField value key = case str (get value key) of
      '0' : 'x' : digits | not (null digits), length digits <= 16, [(n, "")] <- readHex digits -> Right n
      text -> Left ("provenance " ++ key ++ " " ++ text)

runOf :: Domain -> N.NativeObservation -> [WriteEvent] -> Either String Run
runOf domain = runOfAt domain stackPointer

runOfAt :: Domain -> Word32 -> N.NativeObservation -> [WriteEvent] -> Either String Run
runOfAt domain incomingSp observation writes = do
  registers <- mapM (\register -> maybe (Left ("register " ++ N.registerLabel register)) (Right . (,) register) (N.lookupRegister register observation)) comparedRegisters
  cpsr <- maybe (Left "register cpsr") Right (N.lookupRegister Cpsr observation)
  memory <- mapM (\(ident, _, _) -> maybe (Left ("region " ++ regionName ident)) (Right . (,) ident . B.copy) (lookup ident (N.nativeMemory observation))) regions
  retained <- case N.nativeProvenance observation of
    N.Truncated _ -> Right Nothing
    N.Complete _ logged -> do
      unless (map (\(N.Write (N.GuestAddress a) (N.WriteBytes w)) -> (fromIntegral a, fromIntegral w)) logged == [(eventAddress e, eventWidth e) | e <- writes])
        (Left "report writes differ from the parsed provenance")
      Right (Just [event | event <- writes, compared (eventAddress event)])
  let N.InstructionCount instructions = N.nativeInstructions observation
      page = B.copy <$> lookup counterPageId (N.nativeMemory observation)
      inPage address = address .&. 0xbfff_ffff >= counterPageBase && address .&. 0xbfff_ffff < counterPageBase + 0x1000
      pageWrites = length [() | event <- writes, inPage (eventAddress event)]
  pure (Run (N.nativeStatus observation) registers (cpsr .&. controlMask) memory retained (fromIntegral instructions) page pageWrites)
  where
    regions = comparedRegionsAt domain incomingSp
    compared address = or [base <= address && address < base + fromIntegral size | (_, base, size) <- regions]

-- | A case: its row's index in the slot's grid.
newtype CaseKey = CaseKey Int deriving (Eq, Ord, Show)

caseLabel :: String -> Domain -> Slot -> CaseKey -> String
caseLabel role domain slot (CaseKey index) = role ++ "-" ++ domainLabel domain ++ "-" ++ slotTag slot ++ "-" ++ pad (show index)
  where
    pad text = replicate (4 - length text) '0' ++ text

batchLimit :: Int
batchLimit = 4096

-- | Runs the slot's grid against @body@ in @directory@, one runner session per 4096 cases.
runSlot :: FilePath -> FilePath -> String -> Domain -> Slot -> Body -> IO (M.Map CaseKey Run)
runSlot runner directory role domain slot = runRows runner directory role domain slot (map CaseKey [0 .. length (caseGrid slot) - 1])

-- | 'runSlot' over the given rows of the slot's grid.
runRows :: FilePath -> FilePath -> String -> Domain -> Slot -> [CaseKey] -> Body -> IO (M.Map CaseKey Run)
runRows runner directory role domain slot selected =
  runRowsWith runner directory (CaseId . caseLabel role domain slot) domain slot
    [(key, row) | key <- selected, Just row <- [M.lookup key grid]]
  where
    grid = M.fromList (zip (map CaseKey [0 ..]) (caseGrid slot))

-- | Runs explicit rows against @body@, one runner session per 4096 cases, with @labelOf@ naming each
-- case inside its batch directory.
runRowsWith :: FilePath -> FilePath -> (CaseKey -> CaseId) -> Domain -> Slot -> [(CaseKey, Row)] -> Body -> IO (M.Map CaseKey Run)
runRowsWith runner directory labelOf domain slot rows body = do
  results <- forM (zip [0 :: Int ..] (chunks' batchLimit rows)) $ \(batch, batchRows) -> do
    let batchDirectory = directory </> ("batch-" ++ show batch)
    _ <- writeBatch batchDirectory [caseSpec domain body (caseIdText (labelOf key)) slot row | (key, row) <- batchRows]
    loadBatchRuns runner batchDirectory labelOf domain batchRows
  pure (M.unions results)
  where
    chunks' size items = case splitAt size items of
      (chunk, []) -> [chunk | not (null chunk)]
      (chunk, rest) -> chunk : chunks' size rest

-- | Re-executes an existing batch directory, which rejects a case the expected labels do not name.
loadBatchRuns :: FilePath -> FilePath -> (CaseKey -> CaseId) -> Domain -> [(CaseKey, Row)] -> IO (M.Map CaseKey Run)
loadBatchRuns runner batchDirectory labelOf domain rows = do
  observed <- loadObservedBatch runner (batchDirectory </> "batch.json")
  unless (length observed == length rows) (fail (batchDirectory ++ ": observation count differs from the case count"))
  M.fromList <$> forM observed (\(ident, observation) -> do
    key <- maybe (fail (batchDirectory ++ ": unknown case " ++ caseIdText ident)) pure (lookup ident labelled)
    row <- maybe (fail (batchDirectory ++ ": unknown row " ++ show key)) pure (lookup key rows)
    run <- observedRun batchDirectory ident domain (N.GuestAddress (fromIntegral (callerSp (rowStack row)))) observation
    pure (key, run))
  where
    labelled = [(labelOf key, key) | (key, _) <- rows]

-- | The compared run of one observation, using the report's ordered write log.
observedRun :: FilePath -> CaseId -> Domain -> N.GuestAddress -> N.NativeObservation -> IO Run
observedRun batchDirectory ident domain entrySp observation = do
  let reportPath = batchDirectory </> caseIdText ident ++ ".native-result.json"
      incomingSp = fromIntegral (N.guestAddress entrySp)
      failWith problem = fail (reportPath ++ ": " ++ problem)
  reportBytes <- B.readFile reportPath
  report <- either failWith pure (eitherDecodeStrict' reportBytes :: Either String Value)
  writes <- either failWith pure (reportWrites report)
  run <- either failWith pure (runOfAt domain incomingSp observation writes)
  evaluate (forceRun run)

forceRun :: Run -> Run
forceRun run =
  sum (map snd (runRegisters run)) `seq` sum (map (B.length . snd) (runMemory run)) `seq` maybe 0 length (runWrites run) `seq` run

data Outcome = Outcome
  { outcomeCases :: Int
  , outcomeMatches :: Int
  , outcomeFirst :: Maybe (CaseKey, [Difference])
  , -- | Differing cases whose subject run returned.
    outcomeDifferingReturned :: Int
  , -- | Differing cases whose subject run stopped, or is missing.
    outcomeDifferingStopped :: Int
  , outcomeStatuses :: M.Map String Int
  }
  deriving (Eq, Show)

-- | Every subject run against the reference run of the same case; a case missing on either side differs.
outcomeOf :: M.Map CaseKey Run -> M.Map CaseKey Run -> Outcome
outcomeOf reference subject =
  Outcome
    { outcomeCases = length rows
    , outcomeMatches = length (filter (null . snd) rows)
    , outcomeFirst = find (not . null . snd) rows
    , outcomeDifferingReturned = length (filter returned differing)
    , outcomeDifferingStopped = length (filter (not . returned) differing)
    , outcomeStatuses = statusCounts subject
    }
  where
    keys = M.keys (M.union reference subject)
    rows = mapMaybe row keys
    differing = [key | (key, differences) <- rows, not (null differences)]
    returned key = fmap runStatus (M.lookup key subject) == Just Returned
    row key = case (M.lookup key reference, M.lookup key subject) of
      (Just expected, Just actual) -> Just (key, compareRuns expected actual)
      (Just expected, Nothing) -> Just (key, [StatusDiffers (runStatus expected) (OtherStatus "missing")])
      (Nothing, Just actual) -> Just (key, [StatusDiffers (OtherStatus "missing") (runStatus actual)])
      (Nothing, Nothing) -> Nothing

-- | Runs per runner status label.
statusCounts :: M.Map CaseKey Run -> M.Map String Int
statusCounts runs = M.fromListWith (+) [(N.runnerStatusLabel (runStatus run), 1) | run <- M.elems runs]

allReturned :: M.Map CaseKey Run -> Bool
allReturned runs = not (M.null runs) && all ((== Returned) . runStatus) (M.elems runs)
