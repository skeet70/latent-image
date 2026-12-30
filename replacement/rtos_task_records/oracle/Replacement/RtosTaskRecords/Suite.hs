{-# LANGUAGE OverloadedStrings #-}

-- | Task-record create/delete cases over the stock loaders and the owned native entries.
module Replacement.RtosTaskRecords.Suite
  ( Image (..)
  , CaseRun (..)
  , ControlRun (..)
  , Mode (..)
  , Policy (..)
  , PublicationOrder (..)
  , Staged (..)
  , c1Mode
  , runDomain
  , parseOwnedSymbols
  ) where

import Control.Monad (forM, forM_, unless)
import Data.Bits ((.&.), (.|.), shiftL, shiftR, xor)
import qualified Data.ByteString as B
import Data.List (isPrefixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, isJust, maybeToList)
import Data.Word (Word32, Word8)
import Emulation.CachedNativeBatch (BatchReuse, cachedObservedBatch)
import Emulation.NativeObservation
import Emulation.OwnedCase
import Replacement.RtosOwnFirst.Regions (Domain (..), domainLabel)
import Replacement.RtosTaskRecords.Layout
import qualified Replacement.RtosPlatform.Aggregate as Agg
import System.FilePath ((</>))

data Image = Image { imageBase :: Word32, imageBytes :: B.ByteString, imagePlacements :: [Agg.SectionPlacement] }

data Role = Stock | Owned deriving (Eq, Show)

-- | How the owned entries treat a live record, a stale `T+0x8` binding and a clear of a missing definition.
data Policy = RefusePolicy | StockPolicy deriving (Eq, Show)

-- | Where the owned entries write `C+0x24`: after every C/T write behind a DMB, or where stock does.
data PublicationOrder = PublishLast | PublishStock deriving (Eq, Show)

-- | A staged FFBOOT's whole loader as the owned role: the entries branch into `stagedBank`, whose bodies count into
-- the progress pages.
data Staged = Staged
  { stagedLoader :: B.ByteString
  , stagedBank :: (Word32, B.ByteString)
  , -- | `+0xc` and its count routines in the staged loader (K7a's link symbols).
    stagedActivate :: [(Word32, Word32)]
  , -- | Domain B's K7a count routines.
    stagedTaskBank :: Maybe (Word32, B.ByteString)
  , -- | The scheduler's and dispatcher's bank bodies the staged loader branches into (K9, K10).
    stagedSchedulerBank :: Maybe (Word32, B.ByteString)
  , stagedDispatcherBank :: Maybe (Word32, B.ByteString)
  , -- | KD4's bodies outside the loader: the entries' mask calls branch into them.
    stagedInterruptBank :: Maybe (Word32, B.ByteString)
  }

data Mode = Mode { modePolicy :: Policy, modePublication :: PublicationOrder, modeStaged :: Maybe Staged }

-- | The C1 form against the standalone native entries.
c1Mode :: Mode
c1Mode = Mode RefusePolicy PublishLast Nothing

-- | The last four are call sequences from a driver: a create, S1 prepare and the first-entry trampoline up to the task's
-- entry; the same with the dispatcher's no-save entry selecting the prepared task; a reset delete then `+0xc` activate;
-- a reset delete, a create, then activate.
data Op = Create | DeleteReset | DeleteClear | CreatePrepareEntry | CreatePrepareSelect | ResetActivate | ResetCreateActivate
  deriving (Eq, Show)

sequenceOp :: Op -> Bool
sequenceOp op = op `elem` [CreatePrepareEntry, CreatePrepareSelect, ResetActivate, ResetCreateActivate]

-- | The sequence ends at the created task's entry.
entersTask :: Op -> Bool
entersTask op = op `elem` [CreatePrepareEntry, CreatePrepareSelect]

data Kind = Equal | Repair String deriving (Eq, Show)

data Check
  = WordIs String Word32 Word32
  | ByteIs String Word32 Word8
  | RegisterIs Register Word32
  | CpsrControlIs Word32
  | RegionsUnchanged [String]
  | DmbBeforeWrite Word32
  | -- | `C+0x24` at this address is written before any write to the task table.
    ExistsBeforeTasks Word32
  | -- | The progress word at this page offset.
    PageWordIs Word32 Word32
  | PageBytesAre Word32 [Word8]
  | TpidrurwIs Word32
  | FpexcIs Word32
  deriving (Eq, Show)

data Row = Row
  { rowSlot :: Word32
  , rowExists :: Word32
  , rowState :: Word32
  , rowFlags :: Word32
  , rowBound :: Bool
  , rowPriority :: Word32
  , rowStack :: Word32
  , rowAttributes :: Word32
  , rowArgument :: Word32
  , rowEntry :: Word32
  , rowStackBase :: Word32
  , rowClass :: Word32
  , rowMode :: Word32
  , rowCpsr :: Word32
  }
  deriving (Eq, Show)

data Case = Case
  { caseName :: String
  , caseOp :: Op
  , caseRow :: Row
  , caseKind :: Kind
  , caseEqualChecks :: [Check]
  , caseStockChecks :: [Check]
  , caseOwnedChecks :: [Check]
  , caseOwnedOnlyChecks :: [Check]
  }
  deriving (Eq, Show)

data CaseRun = CaseRun
  { caseDomain :: Domain
  , runCohort :: String
  , runName :: String
  , runKind :: Kind
  , runChecks :: [(String, Bool)]
  , runDifferences :: [String]
  , runReuse :: (BatchReuse, BatchReuse)
  }

data ControlRun = ControlRun
  { controlCohort :: String
  , controlName :: String
  , controlCase :: String
  , controlHolds :: Bool
  }

requestBase, stackBase, stackSize, stackPointer, exitAddress :: Word32
requestBase = 0x0100_0000
stackBase = 0x0030_0000
stackSize = 0x1000
stackPointer = stackBase + 0x800
exitAddress = 0x0100_0200

createAddress, deleteAddress :: Domain -> Word32
createAddress DomainA = 0x0004_d094
createAddress DomainB = 0x000d_d054
deleteAddress DomainA = 0x0004_d1a4
deleteAddress DomainB = 0x000d_d168

createExtent, deleteExtent :: Domain -> Word32
createExtent DomainA = 0x110
createExtent DomainB = 0x114
deleteExtent _ = 0x104

dataRegions :: [String]
dataRegions = ["definitions", "tasks", "map"]

seedRegister :: Register -> Word32
seedRegister register = 0xa5a5_0000 + fromIntegral (fromEnum register)

baseRow :: Word32 -> Op -> Row
baseRow slot op =
  Row
    { rowSlot = slot
    , rowExists = if op == Create then 0 else 1
    , rowState = 0
    , rowFlags = 0xff
    , rowBound = True
    , rowPriority = 5
    , rowStack = 0x101
    , rowAttributes = 0x1111_1111
    , rowArgument = 0x2222_2222
    , rowEntry = 0x4000_1000
    , rowStackBase = 0x0080_0000
    , rowClass = 0
    , rowMode = if op == DeleteReset then 1 else 0
    , rowCpsr = 0x13
    }

definitionAddress :: Facts -> Domain -> Word32 -> Word32
definitionAddress facts domain slot =
  fromIntegral
    ( fromIntegral (dfTaskDefinitions (domainFacts facts domain))
        + (fromIntegral slot - 1) * fromIntegral (definitionSize (factsDefinition facts))
        :: Int
    )

taskAddress :: Facts -> Domain -> Word32 -> Word32
taskAddress facts domain slot =
  fromIntegral
    ( fromIntegral (dfTaskTable (domainFacts facts domain))
        + (fromIntegral slot - 1) * fromIntegral (taskSize (factsTask facts))
        :: Int
    )

creationIdAddress :: Facts -> Domain -> Word32 -> Word32
creationIdAddress facts domain slot =
  fromIntegral (fromIntegral (dfTaskSlotIds (domainFacts facts domain)) + (fromIntegral slot - 1) * 4 :: Int)

definitionField :: Facts -> Domain -> Word32 -> Word32 -> Word32
definitionField facts domain slot offset = definitionAddress facts domain slot + offset

taskField :: Facts -> Domain -> Word32 -> Word32 -> Word32
taskField facts domain slot offset = taskAddress facts domain slot + offset

existsField :: Facts -> Domain -> Word32 -> Word32
existsField facts domain slot = definitionField facts domain slot (definitionExists (factsDefinition facts))

definitionBase, taskBase, creationIdBase :: Facts -> Domain -> Word32
definitionBase facts domain = definitionAddress facts domain 0
taskBase facts domain = taskAddress facts domain 0
creationIdBase facts domain = creationIdAddress facts domain 0

definitionRegionSize, taskRegionSize, creationIdRegionSize :: Facts -> Word32
definitionRegionSize facts = (factsTaskSlots facts + 2) * definitionSize (factsDefinition facts)
taskRegionSize facts = (factsTaskSlots facts + 2) * taskSize (factsTask facts)
creationIdRegionSize facts = (factsTaskSlots facts + 2) * 4

staleBinding :: Facts -> Word32 -> Word32
staleBinding facts slot
  | slot < factsTaskSlots facts = slot + 1
  | otherwise = slot - 1

initialWords :: Facts -> Domain -> Row -> [(Word32, Word32)]
initialWords facts domain row =
  concatMap definitionWords slots ++ concatMap taskWords slots ++ mapWords ++ requestWords
  where
    slots = [0 .. factsTaskSlots facts + 1]
    target = rowSlot row
    d = factsDefinition facts
    t = factsTask facts
    domainWords = domainFacts facts domain
    isTarget slot = slot == target
    definitionWords slot =
      let at = definitionAddress facts domain slot
          defaultWords =
            [ (at + definitionAttributes d, 0)
            , (at + definitionArgument d, if slot == 0 then 0xffff_ffff else slot - 1)
            , (at + definitionEntry d, 0)
            , (at + definitionPriority d, 15)
            , (at + definitionStackSize d, 4)
            , (at + definitionStack d, dfDefaultStackWord domainWords)
            , (at + definitionExceptionAttributes d, 0)
            , (at + definitionExceptionHandler d, 0)
            , (at + definitionSlot d, slot)
            , (at + definitionExists d, 0)
            ]
          targetWords =
            [ (at + definitionAttributes d, rowAttributes row)
            , (at + definitionArgument d, rowArgument row)
            , (at + definitionEntry d, rowEntry row)
            , (at + definitionPriority d, rowPriority row)
            , (at + definitionStackSize d, rowStack row)
            , (at + definitionStack d, rowStackBase row)
            , (at + definitionExceptionAttributes d, 0xeeee_eeee)
            , (at + definitionExceptionHandler d, 0xffff_ffff)
            , (at + definitionSlot d, rowSlot row)
            , (at + definitionExists d, rowExists row)
            ]
       in if isTarget slot then targetWords else defaultWords
    taskWords slot =
      let at = taskAddress facts domain slot
          binding =
            if isTarget slot && not (rowBound row)
              then definitionAddress facts domain (staleBinding facts slot)
              else definitionAddress facts domain slot
          defaultWords =
            [ (at + taskNext t, 0)
            , (at + taskPrev t, 0)
            , (at + taskDefinition t, binding)
            , (at + taskState t, 15 `shiftL` 8)
            , (at + taskExceptionPattern t, 0)
            , (at + taskWait t, 0)
            , (at + taskSavedSp t, 0)
            , (at + taskResumePc t, 0)
            , (at + taskDomain t, dfDomainId domainWords)
            , (at + taskTerminatePending t, 0)
            , (at + taskPriorityChangePending t, 0)
            , (at + taskCancelPending t, 0)
            , (at + taskContextDiscarded t, 0)
            , (at + taskPendingPriority t, 0)
            ]
          targetWords =
            [ (at + taskNext t, 0)
            , (at + taskPrev t, 0)
            , (at + taskDefinition t, binding)
            , (at + taskState t, rowState row .|. (0xff `shiftL` 8) .|. (rowFlags row `shiftL` 16))
            , (at + taskExceptionPattern t, 0xeeee_eeee)
            , (at + taskWait t, 0)
            , (at + taskSavedSp t, 0x1111_1111)
            , (at + taskResumePc t, 0x2222_2222)
            , (at + taskDomain t, 0)
            , (at + taskTerminatePending t, 0xaaaa_aaaa)
            , (at + taskPriorityChangePending t, 0xbbbb_bbbb)
            , (at + taskCancelPending t, 0xcccc_cccc)
            , (at + taskContextDiscarded t, 0xdddd_dddd)
            , (at + taskPendingPriority t, 0x9999_9999)
            ]
       in if isTarget slot then targetWords else defaultWords
    mapWords = [(creationIdAddress facts domain slot, 0) | slot <- slots]
    requestWords =
      [ (requestBase, rowAttributes row)
      , (requestBase + 0x04, rowArgument row)
      , (requestBase + 0x08, rowEntry row)
      , (requestBase + 0x0c, rowPriority row)
      , (requestBase + 0x10, rowStack row)
      , (requestBase + 0x14, rowStackBase row)
      ]

overlay :: Word32 -> Word32 -> [(Word32, Word32)] -> B.ByteString
overlay base size words' = B.concat (pieces 0 ordered)
  where
    sizeI = fromIntegral size :: Int
    ordered =
      M.toAscList
        ( M.fromList
            [ (fromIntegral (address - base) :: Int, value)
            | (address, value) <- words'
            , address >= base
            , address + 4 <= base + size
            ]
        )
    pieces cursor [] = [B.replicate (sizeI - cursor) 0]
    pieces cursor ((offset, value) : rest) =
      B.replicate (offset - cursor) 0 : word32le value : pieces (offset + 4) rest

slice :: Word32 -> B.ByteString -> Word32 -> Word32 -> B.ByteString
slice base bytes address size
  | address < base || address + size > base + fromIntegral (B.length bytes) = error "task-record code slice is outside its image"
  | otherwise = B.take (fromIntegral size) (B.drop (fromIntegral (address - base)) bytes)

expectedResult :: Facts -> Mode -> Role -> Op -> Row -> Word32
expectedResult _facts _mode Stock op row = case op of
  Create -> if rowExists row /= 0 then statusAlreadyExists else 0
  CreatePrepareEntry -> rowArgument row
  CreatePrepareSelect -> rowArgument row
  ResetActivate -> statusNotCreated
  _ -> 0
expectedResult facts mode Owned op row = case op of
  Create
    | invalidSlot -> statusInvalid
    | rowExists row /= 0 -> statusAlreadyExists
    | refusing && rowState row /= 0 -> statusAlreadyExists
    | refusing && not (rowBound row) -> statusInvalid
    | rowPriority row < 1 || rowPriority row > 16 -> statusInvalid
    | rowStack row > 0xffff_fffc -> statusInvalid
    | otherwise -> 0
  DeleteClear
    | invalidSlot -> statusInvalid
    | refusing && rowExists row == 0 -> statusAlreadyExists
    | otherwise -> 0
  DeleteReset
    | invalidSlot -> statusInvalid
    | refusing && rowState row /= 0 -> statusAlreadyExists
    | refusing && not (rowBound row) -> statusInvalid
    | otherwise -> 0
  _ -> expectedResult facts mode Stock op row
  where
    invalidSlot = rowSlot row == 0 || rowSlot row > factsTaskSlots facts
    refusing = modePolicy mode == RefusePolicy

-- | `+0xc` on a task whose definition is withdrawn.
statusNotCreated :: Word32
statusNotCreated = 0xffff_ffd6

statusAlreadyExists, statusInvalid :: Word32
statusAlreadyExists = 0xffff_ffd7
statusInvalid = 0xffff_ffee

standardChecks :: Op -> Row -> [Check]
standardChecks op row =
  [ RegisterIs register (seedRegister register)
  | register <- keptRegisters op
  ]
    ++ [ RegisterIs Sp (finalSp op row)
       , CpsrControlIs (exitCpsr op row)
       ]

-- | The trampoline leaves SVC mode with I clear and F set (`0x43728`); every other case restores the caller's.
exitCpsr :: Op -> Row -> Word32
exitCpsr op row = if entersTask op then 0x53 else cpsrControl (rowCpsr row)

-- | The dispatcher's no-save entry uses r4 to r6 and loads the task's saved SP.
keptRegisters :: Op -> [Register]
keptRegisters CreatePrepareSelect = [R7 .. R11]
keptRegisters _ = [R4 .. R11]

finalSp :: Op -> Row -> Word32
finalSp CreatePrepareSelect row = initialSp row
finalSp _ _ = stackPointer

-- | The stack top create and prepare give `row`'s task: its size rounded up to a word.
initialSp :: Row -> Word32
initialSp row = rowStackBase row + ((rowStack row + 3) .&. 0xffff_fffc)

checksFor :: Facts -> Domain -> Role -> Case -> [Check]
checksFor facts domain role one =
  standardChecks (caseOp one) (caseRow one)
    ++ case role of
      Stock -> case caseKind one of
        Equal -> caseEqualChecks one
        Repair _ -> caseStockChecks one
      Owned -> case caseKind one of
        Equal -> caseEqualChecks one ++ caseOwnedOnlyChecks one
        Repair _ -> caseOwnedChecks one ++ caseOwnedOnlyChecks one
  where
    _unused = (facts, domain)

check :: Facts -> Domain -> Case -> NativeObservation -> Check -> Either String ()
check facts domain one observation check' = case check' of
  WordIs region address value -> expectWord region address value
  ByteIs region address value -> do
    bytes <- readRegion region
    let base = regionBase region
    if address < base || address >= base + fromIntegral (B.length bytes)
      then Left ("address " ++ showHexWord address ++ " is outside " ++ region)
      else
        let actual = B.index bytes (fromIntegral (address - base))
         in unless (actual == value) (Left (region ++ " " ++ showHexWord address ++ " is " ++ showHexWord (fromIntegral actual) ++ ", expected " ++ showHexWord (fromIntegral value)))
  RegisterIs register value ->
    case lookupRegister register observation of
      Just actual | actual == value -> Right ()
      Just actual -> Left (registerLabel register ++ " is " ++ showHexWord actual ++ ", expected " ++ showHexWord value)
      Nothing -> Left ("missing register " ++ registerLabel register)
  CpsrControlIs value ->
    case lookupRegister Cpsr observation of
      Just actual
        | cpsrControl actual == cpsrControl value -> Right ()
        | otherwise -> Left ("cpsr control " ++ showHexWord (cpsrControl actual) ++ ", expected " ++ showHexWord (cpsrControl value))
      Nothing -> Left "missing register cpsr"
  RegionsUnchanged regions -> forM_ regions $ \region -> do
    actual <- readRegion region
    unless (actual == initialRegion region) (Left ("region " ++ region ++ " changed"))
  DmbBeforeWrite address -> case nativeKernel observation >>= observedOrder of
    Just order ->
      let writes = [index | (index, OrderedWrite (Write (GuestAddress at) _) _) <- zip [0 ..] order, at == fromIntegral address]
       in case writes of
            [] -> Left ("no write to " ++ showHexWord address)
            (first : _) ->
              if any (== OrderedBarrier Dmb) (take first order)
                then Right ()
                else Left ("no DMB before " ++ showHexWord address)
    Nothing -> Left "no ordered log"
  ExistsBeforeTasks address -> case nativeKernel observation >>= observedOrder of
    Just order ->
      let writes = [(index, at) | (index, OrderedWrite (Write (GuestAddress at) _) _) <- zip [0 :: Int ..] order]
          low = taskBase facts domain
          high = low + taskRegionSize facts
       in case ([index | (index, at) <- writes, at == fromIntegral address], [index | (index, at) <- writes, at >= fromIntegral low, at < fromIntegral high]) of
            ([], _) -> Left ("no write to " ++ showHexWord address)
            (first : _, tasks) -> unless (all (> first) tasks) (Left ("a task-table write precedes " ++ showHexWord address))
    Nothing -> Left "no ordered log"
  PageWordIs offset value -> expectWord pageRegionName (fst (progressPages domain) + recordPageOffset domain + offset) value
  PageBytesAre offset values -> do
    bytes <- readRegion pageRegionName
    let at = fromIntegral (recordPageOffset domain + offset)
        actual = B.unpack (B.take (length values) (B.drop at bytes))
    unless (actual == values) (Left ("page bytes at " ++ showHexWord offset ++ " are " ++ show actual ++ ", expected " ++ show values))
  TpidrurwIs value -> kernelWord "TPIDRURW" observedTpidrurw value
  FpexcIs value -> kernelWord "FPEXC" observedFpexc value
  where
    d = factsDefinition facts
    t = factsTask facts
    kernelWord name field value = case nativeKernel observation >>= field of
      Just actual | actual == value -> Right ()
      other -> Left (name ++ " is " ++ maybe "unobserved" showHexWord other ++ ", expected " ++ showHexWord value)
    readRegion region = case lookup (RegionId region) (nativeMemory observation) of
      Just bytes -> Right bytes
      Nothing -> Left ("missing region " ++ region)
    initialRegion "definitions" =
      overlay (definitionBase facts domain) (definitionRegionSize facts) (initialWords facts domain (caseRow one))
    initialRegion "tasks" =
      overlay (taskBase facts domain) (taskRegionSize facts) (initialWords facts domain (caseRow one))
    initialRegion "map" =
      overlay (creationIdBase facts domain) (creationIdRegionSize facts) (initialWords facts domain (caseRow one))
    initialRegion _ = B.empty
    expectWord region address value = do
      bytes <- readRegion region
      let base = regionBase region
      if address < base || address + 4 > base + fromIntegral (B.length bytes)
        then Left ("address " ++ showHexWord address ++ " is outside " ++ region)
        else
          let actual = readWordAt bytes (fromIntegral (address - base))
           in unless (actual == value) (Left (region ++ " " ++ showHexWord address ++ " is " ++ showHexWord actual ++ ", expected " ++ showHexWord value))
    regionBase "definitions" = definitionBase facts domain
    regionBase "tasks" = taskBase facts domain
    regionBase "map" = creationIdBase facts domain
    regionBase "progress-pages" = fst (progressPages domain)
    regionBase "kernel" = dataAddress domain kernelBase
    regionBase _ = 0
    _unused = (d, t)

showHexWord :: Word32 -> String
showHexWord value = "0x" ++ showHex' value
  where
    showHex' 0 = "0"
    showHex' n = reverse (go n)
    go 0 = []
    go n = let (q, r) = n `divMod` 16 in "0123456789abcdef" !! fromIntegral r : go q

describe :: Check -> String
describe check' = case check' of
  WordIs region address value -> region ++ " " ++ showHexWord address ++ " = " ++ showHexWord value
  ByteIs region address value -> region ++ " " ++ showHexWord address ++ " byte = " ++ showHexWord (fromIntegral value)
  RegisterIs register value -> registerLabel register ++ " = " ++ showHexWord value
  CpsrControlIs value -> "cpsr control = " ++ showHexWord (cpsrControl value)
  RegionsUnchanged regions -> "unchanged " ++ unwords regions
  DmbBeforeWrite address -> "dmb before " ++ showHexWord address
  ExistsBeforeTasks address -> showHexWord address ++ " written before the task table"
  PageWordIs offset value -> "page " ++ showHexWord offset ++ " = " ++ showHexWord value
  PageBytesAre offset values -> "page bytes " ++ showHexWord offset ++ " = " ++ show values
  TpidrurwIs value -> "tpidrurw = " ++ showHexWord value
  FpexcIs value -> "fpexc = " ++ showHexWord value

regionDifferences :: [String] -> NativeObservation -> NativeObservation -> [String]
regionDifferences regions stock owned =
  [ "region " ++ region ++ " differs"
  | region <- regions
  , M.lookup (RegionId region) (M.fromList (nativeMemory stock)) /= M.lookup (RegionId region) (M.fromList (nativeMemory owned))
  ]

cohortOf :: Case -> String
cohortOf one = case caseName one of
  "smoke-create" -> "smoke"
  "smoke-delete" -> "smoke"
  _ -> "core"

-- | The C1-form cases.
cases :: Facts -> Domain -> [Case]
cases facts domain =
  [ Case "create-new" Create (baseRow 7 Create) Equal [RegisterIs R0 0] [] [] [dmb 7]
  , Case "create-priority-1" Create (baseRow 8 Create) {rowPriority = 1} Equal [RegisterIs R0 0] [] [] [dmb 8]
  , Case "create-priority-16" Create (baseRow 9 Create) {rowPriority = 16} Equal [RegisterIs R0 0] [] [] [dmb 9]
  , Case "create-class-2" Create (baseRow 10 Create) {rowClass = 2} Equal [RegisterIs R0 0] [] [] [dmb 10]
  , Case "create-flags" Create (baseRow 11 Create) {rowFlags = 0xff} Equal [RegisterIs R0 0] [] [] [dmb 11]
  , Case "create-masked" Create (baseRow 12 Create) {rowCpsr = 0xd3} Equal [RegisterIs R0 0] [] [] [dmb 12]
  , Case "create-existing" Create (baseRow 13 Create) {rowExists = 1} Equal [RegisterIs R0 statusAlreadyExists] [] [] []
  , Case
      "create-priority-0"
      Create
      (baseRow 14 Create) {rowPriority = 0}
      (Repair "priority 0 is refused without a write")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (cfield 14 (definitionPriority d)) 0xffff_ffff
      , WordIs "definitions" (exists 14) 1
      , ByteIs "tasks" (tfield 14 (taskPriority t)) 0xff
      ]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "create-priority-17"
      Create
      (baseRow 15 Create) {rowPriority = 17}
      (Repair "priority 17 is refused without a write")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (cfield 15 (definitionPriority d)) 16
      , WordIs "definitions" (exists 15) 1
      , ByteIs "tasks" (tfield 15 (taskPriority t)) 16
      ]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "create-live-ready"
      Create
      (baseRow 16 Create) {rowState = 1}
      (Repair "a ready task record is refused without a write")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (exists 16) 1
      , ByteIs "tasks" (tfield 16 (taskState t)) 0
      , ByteIs "tasks" (tfield 16 (taskFlags t)) 0xf8
      , ByteIs "tasks" (tfield 16 (taskPriority t)) 4
      ]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "create-live-wait"
      Create
      (baseRow 17 Create) {rowState = 0x12}
      (Repair "a blocked task record is refused without a write")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 17) 1, ByteIs "tasks" (tfield 17 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "create-live-queued"
      Create
      (baseRow 18 Create) {rowState = 0x32}
      (Repair "an owner-lock-queued task record is refused without a write")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 18) 1, ByteIs "tasks" (tfield 18 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "create-unbound"
      Create
      (baseRow 19 Create) {rowBound = False}
      (Repair "a stale definition pointer is refused without a write")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (exists 19) 1
      , ByteIs "tasks" (tfield 19 (taskPriority t)) 15
      ]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "create-stack-wrap"
      Create
      (baseRow 20 Create) {rowStack = 0xffff_fffd}
      (Repair "stack bytes whose rounding wraps are refused without a write")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (cfield 20 (definitionStackSize d)) 0
      , WordIs "definitions" (exists 20) 1
      ]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "create-slot-0"
      Create
      (baseRow 0 Create)
      (Repair "slot 0 is refused instead of writing C[-1]")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 0) 1, ByteIs "tasks" (tfield 0 (taskState t)) 0]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "create-slot-121"
      Create
      (baseRow 121 Create)
      (Repair "slot 121 is refused instead of writing C[120]")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 121) 1]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case "delete-reset" DeleteReset (baseRow 7 DeleteReset) Equal [RegisterIs R0 0] [] [] [dmb 7]
  , Case "delete-reset-class-2" DeleteReset (baseRow 8 DeleteReset) {rowClass = 2} Equal [RegisterIs R0 0] [] [] [dmb 8]
  , Case "delete-reset-masked" DeleteReset (baseRow 9 DeleteReset) {rowCpsr = 0x93} Equal [RegisterIs R0 0] [] [] [dmb 9]
  , Case "delete-clear" DeleteClear (baseRow 10 DeleteClear) {rowState = 1} Equal [RegisterIs R0 0] [] [] []
  , Case
      "delete-clear-nonexistent"
      DeleteClear
      (baseRow 11 DeleteClear) {rowExists = 0}
      (Repair "clearing a missing definition is refused")
      []
      [RegisterIs R0 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-nonexistent"
      DeleteReset
      (baseRow 12 DeleteReset) {rowExists = 0}
      Equal
      [ RegisterIs R0 0
      , WordIs "definitions" (cfield 12 (definitionAttributes d)) 0
      , WordIs "definitions" (cfield 12 (definitionPriority d)) 15
      , WordIs "definitions" (cfield 12 (definitionStackSize d)) 4
      , WordIs "definitions" (exists 12) 0
      , ByteIs "tasks" (tfield 12 (taskState t)) 0
      ]
      []
      []
      [dmb 12]
  , Case
      "delete-reset-live-ready"
      DeleteReset
      (baseRow 13 DeleteReset) {rowState = 1}
      (Repair "an active task is not reset under the caller")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 13) 0, ByteIs "tasks" (tfield 13 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-live-wait"
      DeleteReset
      (baseRow 14 DeleteReset) {rowState = 0x12}
      (Repair "a blocked task is not reset under the caller")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 14) 0, ByteIs "tasks" (tfield 14 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-live-queued"
      DeleteReset
      (baseRow 15 DeleteReset) {rowState = 0x32}
      (Repair "an owner-lock-queued task is not reset under the caller")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 15) 0, ByteIs "tasks" (tfield 15 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-live-suspended"
      DeleteReset
      (baseRow 16 DeleteReset) {rowState = 4}
      (Repair "a suspended task is not reset under the caller")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 16) 0, ByteIs "tasks" (tfield 16 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-unbound"
      DeleteReset
      (baseRow 17 DeleteReset) {rowBound = False}
      (Repair "a stale definition pointer is refused without a write")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 17) 0, ByteIs "tasks" (tfield 17 (taskPriority t)) 15]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-unpublished-live"
      DeleteReset
      (baseRow 18 DeleteReset) {rowExists = 0, rowState = 1}
      (Repair "an unpublished active task is not reset under the caller")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 18) 0, ByteIs "tasks" (tfield 18 (taskState t)) 0]
      [RegisterIs R0 statusAlreadyExists, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-unpublished-unbound"
      DeleteReset
      (baseRow 19 DeleteReset) {rowExists = 0, rowBound = False}
      (Repair "an unpublished stale definition pointer is refused without a write")
      []
      [RegisterIs R0 0, WordIs "definitions" (exists 19) 0, ByteIs "tasks" (tfield 19 (taskPriority t)) 15]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-slot-0"
      DeleteReset
      (baseRow 0 DeleteReset) {rowExists = 1}
      (Repair "slot 0 is refused instead of resetting C[-1]")
      []
      [ RegisterIs R0 0
      , WordIs "definitions" (cfield 0 (definitionPriority d)) 15
      , WordIs "definitions" (exists 0) 0
      ]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case
      "delete-reset-slot-121"
      DeleteReset
      (baseRow 121 DeleteReset) {rowExists = 1}
      (Repair "slot 121 is refused instead of resetting C[120]")
      []
      [RegisterIs R0 0, WordIs "definitions" (cfield 121 (definitionPriority d)) 15, WordIs "definitions" (exists 121) 0]
      [RegisterIs R0 statusInvalid, RegionsUnchanged dataRegions]
      []
  , Case "smoke-create" Create (baseRow 1 Create) Equal [RegisterIs R0 0] [] [] [dmb 1]
  , Case "smoke-delete" DeleteReset (baseRow 1 DeleteReset) Equal [RegisterIs R0 0] [] [] [dmb 1]
  ]
  where
    d = factsDefinition facts
    t = factsTask facts
    cfield slot offset = definitionField facts domain slot offset
    tfield slot offset = taskField facts domain slot offset
    exists slot = existsField facts domain slot
    dmb slot = DmbBeforeWrite (exists slot)

-- | The domain's counter pages, through the uncached alias; staged bodies write into them.
progressPages :: Domain -> (Word32, Word32)
progressPages DomainA = (0x40b2_0000, 0x1000)
progressPages DomainB = Agg.domainBPages

-- | The record counters' page. Domain B's is per core, and its cases run as core 1.
recordPageOffset :: Domain -> Word32
recordPageOffset DomainA = 0x400
recordPageOffset DomainB = 0x440

-- | Domain B's CP14 identity is core 1's.
cp14Identity :: Domain -> Maybe Word32
cp14Identity DomainA = Nothing
cp14Identity DomainB = Just 0x8003

-- | A domain-A scheduler word's address in `domain`.
dataAddress :: Domain -> Word32 -> Word32
dataAddress DomainA address = address
dataAddress DomainB address = address + 0x8_ffc0

-- | The stock scheduler code a sequence runs.
data SchedulerCode = SchedulerCode
  { prepare, insert, trampoline, notify, noSaveEntry, fpexcClear, activation :: (Word32, Word32) }

schedulerCode :: Domain -> SchedulerCode
schedulerCode DomainA = SchedulerCode
  { prepare = (0x43f70, 0x2c), insert = (0x43ca4, 0x7c), trampoline = (0x43728, 0x34), notify = (0x44018, 0x2c)
  , noSaveEntry = (0x43688, 0xa0), fpexcClear = (0x4252c, 0x28), activation = (0x44f2c, 0x1c4) }
schedulerCode DomainB = SchedulerCode
  { prepare = (0xd3f2c, 0x2c), insert = (0xd3c60, 0x7c), trampoline = (0xd3728, 0x34), notify = (0xd3fd4, 0x30)
  , noSaveEntry = (0xd3688, 0xa0), fpexcClear = (0xd252c, 0x28), activation = (0xd4eec, 0x1c4) }

pageRegionName :: String
pageRegionName = "progress-pages"

-- | `xm1_trace_wire::task_record_progress` words.
pageCalls, pageCreated, pageEntered, pageReturned, pageDifferences :: Word32
pageCalls = 0x08
pageCreated = 0x0c
pageEntered = 0x10
pageReturned = 0x14
pageDifferences = 0x18

-- | The `task_record_progress` difference byte a case meets, and whether every policy refuses it.
named :: String -> Maybe (Int, Bool)
named name = lookup name
  [ ("create-slot-0", (0, True)), ("create-slot-121", (0, True))
  , ("delete-reset-slot-0", (0, True)), ("delete-reset-slot-121", (0, True))
  , ("create-priority-0", (1, True)), ("create-priority-17", (1, True))
  , ("create-stack-wrap", (2, True))
  , ("create-live-ready", (3, False)), ("create-live-wait", (3, False)), ("create-live-queued", (3, False))
  , ("create-unbound", (4, False))
  , ("delete-reset-live-ready", (5, False)), ("delete-reset-live-wait", (5, False)), ("delete-reset-live-queued", (5, False))
  , ("delete-reset-live-suspended", (5, False)), ("delete-reset-unpublished-live", (5, False))
  , ("delete-reset-unbound", (6, False)), ("delete-reset-unpublished-unbound", (6, False))
  , ("delete-clear-nonexistent", (7, False)) ]

-- | The cases under `mode`. Under `StockPolicy` the live, stale and missing-definition cases compare equal to stock;
-- a staged owned role also checks the progress page, and runs the call sequences.
modeCases :: Mode -> Facts -> Domain -> [Case]
modeCases mode facts domain = map (staged . publication . policy) (cases facts domain) ++ concat [sequences staged' facts domain | Just staged' <- [modeStaged mode]]
  where
    policy one = case named (caseName one) of
      Just (_, False) | modePolicy mode == StockPolicy ->
        one { caseKind = Equal, caseEqualChecks = caseStockChecks one, caseStockChecks = [], caseOwnedChecks = []
            , caseOwnedOnlyChecks = [DmbBeforeWrite (existsField facts domain (rowSlot (caseRow one))) | caseOp one /= DeleteClear] }
      _ -> one
    publication one = case modePublication mode of
      PublishStock -> one {caseOwnedOnlyChecks = map stockOrder (caseOwnedOnlyChecks one)}
      PublishLast -> one
    stockOrder (DmbBeforeWrite address) = ExistsBeforeTasks address
    stockOrder other = other
    staged one = case modeStaged mode of
      Just _ -> one {caseOwnedOnlyChecks = caseOwnedOnlyChecks one ++ pageChecks one}
      Nothing -> one
    pageChecks one =
      let row = caseRow one
          op = caseOp one
          status = expectedResult facts mode Owned op row
          code = case op of
            Create -> 1
            DeleteReset -> 2
            _ -> 3
          slot = rowSlot row
          difference = fmap fst (named (caseName one))
       in [ PageWordIs pageCalls (if op == Create then 1 else 0x10000)
          , PageWordIs pageEntered ((code `shiftL` 24) .|. (((rowClass row `shiftL` 16) .|. slot) .&. 0xff_ffff))
          , PageWordIs pageReturned ((code `shiftL` 24) .|. ((status .&. 0xff) `shiftL` 16) .|. (slot .&. 0xffff))
          , PageWordIs pageCreated (if op == Create && status == 0 then 0x1_0000 .|. slot else 0)
          , PageBytesAre pageDifferences [if difference == Just index then 1 else 0 | index <- [0 .. 7]]
          ]

-- | S1 prepare, the dispatcher and the first-entry trampoline on a created task, and `+0xc` after a reset delete. In the
-- staged role `+0xc` is K7a's; prepare is K9's and the trampoline and dispatcher K10's when their banks are staged, and
-- their counter pages then name the calls.
sequences :: Staged -> Facts -> Domain -> [Case]
sequences staged facts domain =
  [ Case "create-prepare-entry" CreatePrepareEntry (baseRow 30 Create) {rowEntry = taskEntry} Equal
      [ RegisterIs R0 0x2222_2222, ByteIs "tasks" (tfield 30 (taskState t)) 1
      , WordIs "tasks" (tfield 30 (taskSavedSp t)) (0x0080_0000 + 0x104), WordIs "tasks" (tfield 30 (taskResumePc t)) (fst (trampoline (schedulerCode domain))) ]
      [] [] (created 30 ++ schedulerCalls prepareKept 30 ++ dispatcherCalls)
  , Case "create-prepare-select" CreatePrepareSelect (baseRow 33 Create) {rowEntry = taskEntry} Equal
      [ RegisterIs R0 0x2222_2222, ByteIs "tasks" (tfield 33 (taskState t)) 1
      , WordIs "kernel" (dataAddress domain selectedTask) (taskAddress facts domain 33), WordIs "kernel" (dataAddress domain runningTask) (taskAddress facts domain 33)
      , TpidrurwIs 33, FpexcIs 0 ]
      [] [] (created 33 ++ schedulerCalls prepareSelected 33 ++ dispatcherCalls)
  , Case "reset-activate" ResetActivate (baseRow 31 DeleteReset) Equal [RegisterIs R0 statusNotCreated, ByteIs "tasks" (tfield 31 (taskState t)) 0] [] [] []
  , Case "reset-create-activate" ResetCreateActivate (baseRow 32 DeleteReset) Equal [RegisterIs R0 0, ByteIs "tasks" (tfield 32 (taskState t)) 1] [] [] []
  ]
  where
    t = factsTask facts
    tfield slot offset = taskField facts domain slot offset
    created slot = [PageWordIs pageCreated (0x1_0000 .|. slot)]
    -- One call of `index`'s outcome, and `LAST` naming it, the slot and the row's 0-based priority.
    schedulerCalls index slot = concat
      [ [ PageWordIs (schedulerPage + 0x10 + 4 * index) 1
        , PageWordIs (schedulerPage + 0x08) (index .|. lastTask slot `shiftL` 5) ]
      | isJust (stagedSchedulerBank staged) ]
    -- `scheduler_progress::LAST`, and `domain_b_progress::last_task` with its `LAST_VALUE_SHIFT`.
    lastTask slot
      | domain == DomainA = ((slot - 1) * taskSize t) .|. 4 `shiftL` 13
      | otherwise = ((taskAddress facts domain slot .&. 0xf_ffff) `shiftR` 2) .|. 4 `shiftL` 18
    dispatcherCalls = [PageWordIs (dispatcherPage + 0x10 + 4 * firstEntries) 1 | isJust (stagedDispatcherBank staged)]
    schedulerPage = (if domain == DomainA then 0xb00 else 0x700) - recordPageOffset domain
    dispatcherPage = (if domain == DomainA then 0xa00 else 0x800) - recordPageOffset domain
    -- `scheduler_progress` and `dispatch_progress` counter indices.
    (prepareKept, prepareSelected, firstEntries) = (9, 10, 7)

-- | The sequence driver's region: the lock-method stubs `+0xc`/`+0x10` call, the task entry (the sequence's stop
-- address), then the driver.
driverBase, acquireStub, releaseStub, taskEntry, driverEntry :: Word32
driverBase = 0x0100_0400
acquireStub = driverBase
releaseStub = driverBase + 0x08
taskEntry = driverBase + 0x0c
driverEntry = driverBase + 0x20

-- | The scheduler words the sequences read, at domain A's addresses: the handler-context word `0x400545a4`, the running domain's
-- configuration pointer `0x400545c8` and that configuration, the running task `0x40054760` and the tick at
-- `0x40054770`. The configuration's queue words point into `queuesBase`.
kernelBase, kernelBytes, configuration, runningTask, selectedTask, queuesBase, queuesBytes :: Word32
kernelBase = 0x4005_45a0
kernelBytes = 0x1e0
configuration = 0x4005_45cc
runningTask = 0x4005_4760
selectedTask = 0x4005_4768
queuesBase = 0x0100_1000
queuesBytes = 0x100

-- | Sixteen empty ready queues, the ready bitmap, the selected-task word (a priority-0 record, so no insert asks for a
-- dispatch), the dispatch word and that record. `CreatePrepareSelect` keeps the selected word where the dispatcher
-- reads it, with nothing selected.
kernelWords :: Facts -> Domain -> Op -> [(Word32, Word32)]
kernelWords facts domain op =
  [ (at 0x4005_45a4, 0), (at 0x4005_45c8, record)
  , (record, domainClass), (record + 0x0c, acquireStub), (record + 0x10, releaseStub)
  , (record + 0x20, queuesBase), (record + 0x24, queuesBase + 0x80), (record + 0x2c, if op == CreatePrepareSelect then at selectedTask else queuesBase + 0x84)
  , (record + 0x30, queuesBase + 0x88), (record + 0x44, taskAddress facts domain 1)
  , (record + 0x48, factsTaskSlots facts), (record + 0x7c, fst (trampoline (schedulerCode domain)))
  , (at runningTask + 0x10, 0x1234) ]
  where
    at = dataAddress domain
    record = at configuration
    domainClass = if domain == DomainA then 1 else 2

queueWords :: [(Word32, Word32)]
queueWords =
  concat [[(head', head'), (head' + 4, head')] | index <- [0 .. 15], let head' = queuesBase + 8 * index]
    ++ [(queuesBase + 0x84, queuesBase + 0x90)]

-- | The driver for `op` on `row`'s slot, at `driverEntry`.
driverWords :: Facts -> Domain -> Op -> Row -> [Word32]
driverWords facts domain op row = encodeDriver driverEntry $ case op of
  CreatePrepareSelect -> createAndPrepare ++ [Jump (fst (noSaveEntry code))]
  CreatePrepareEntry ->
    createAndPrepare ++ load 3 (dataAddress domain runningTask) ++ load 1 task ++ [Word 0xe5831000, Jump (fst (trampoline code))]
  ResetActivate -> [Word 0xe92d4010] ++ reset ++ activate ++ [Word 0xe8bd8010]
  ResetCreateActivate -> [Word 0xe92d4010] ++ reset ++ load 0 slot ++ load 1 requestBase ++ [Call (createAddress domain)] ++ activate ++ [Word 0xe8bd8010]
  _ -> []
  where
    code = schedulerCode domain
    slot = rowSlot row
    task = taskAddress facts domain slot
    createAndPrepare = load 0 slot ++ load 1 requestBase ++ [Call (createAddress domain)] ++ load 0 (dataAddress domain configuration) ++ load 1 task ++ [Call (fst (prepare code))]
    reset = load 0 slot ++ [Word 0xe3a01001, Call (deleteAddress domain)]
    activate = load 0 slot ++ [Call (fst (activation code))]
    load register value = [Word (movw register (value .&. 0xffff)), Word (movt register (value `shiftR` 16))]

data Instruction = Word Word32 | Call Word32 | Jump Word32

encodeDriver :: Word32 -> [Instruction] -> [Word32]
encodeDriver _ [] = []
encodeDriver address (instruction : rest) = encoded : encodeDriver (address + 4) rest
  where
    offset target = ((target - address - 8) `shiftR` 2) .&. 0xff_ffff
    encoded = case instruction of
      Word word -> word
      Call target -> 0xeb00_0000 .|. offset target
      Jump target -> 0xea00_0000 .|. offset target

movw, movt :: Word32 -> Word32 -> Word32
movw register immediate = 0xe300_0000 .|. ((immediate .&. 0xf000) `shiftL` 4) .|. (register `shiftL` 12) .|. (immediate .&. 0xfff)
movt register immediate = 0xe340_0000 .|. ((immediate .&. 0xf000) `shiftL` 4) .|. (register `shiftL` 12) .|. (immediate .&. 0xfff)

-- | Regions both roles' states are compared over.
comparedRegions :: Case -> [String]
comparedRegions one = dataRegions ++ concat [["kernel", "queues"] | sequenceOp (caseOp one)]

-- | The extents a sequence executes beyond the entries: S1 prepare and insert, the trampoline, notify, the dispatcher
-- from its no-save entry with stock's FPEXC clear, `+0xc` (K7a's in the owned role, with its count routines), the staged
-- scheduler and dispatcher banks and the driver's functions.
sequenceFunctions :: Domain -> Role -> Staged -> Int -> [(Word32, Word32)]
sequenceFunctions domain role staged driverBytes =
  map ($ schedulerCode domain) [prepare, insert, trampoline, notify, noSaveEntry, fpexcClear]
    ++ (case role of
          Stock -> [activation (schedulerCode domain)]
          Owned -> stagedActivate staged ++ [(address, fromIntegral (B.length bytes)) | (address, bytes) <- sequenceBanks staged])
    ++ [(acquireStub, 8), (releaseStub, 4), (taskEntry, 4), (driverEntry, fromIntegral driverBytes)]

sequenceBanks :: Staged -> [(Word32, B.ByteString)]
sequenceBanks staged = catMaybes [stagedTaskBank staged, stagedSchedulerBank staged, stagedDispatcherBank staged]

-- | A case on a staged FFBOOT's loader. The stock role runs the pinned loader whole; the owned role runs the staged
-- loader, its bank body and the progress pages. `symbols` are the K7c link's.
stagedCaseFor :: Facts -> Mode -> Domain -> Role -> Image -> Staged -> [(String, Word32, Word32)] -> Case -> CaseSpec
stagedCaseFor facts mode domain role stockImage staged symbols one =
  CaseSpec
    { caseId = caseName one ++ "-" ++ domainLabel domain
    , caseProvenance = "X-M1 1.50 task-record stock ABI, x70view 55436fc85c0560dd252b0410af6f2427fe198cd3; synthetic C/T/map and scheduler state"
    , caseExclusion = "Synthetic task tables, request record and one-domain scheduler configuration; no object queue or stack-check consumer."
    , caseEntry = GuestAddress (fromIntegral entry)
    , caseExit = GuestAddress (fromIntegral exitAddress)
    , caseRegions = codeRegions ++ dataRegions' ++ sequenceRegions
    , caseFunctions = [(GuestAddress (fromIntegral address), size) | (address, size) <- functions]
    , caseInitial =
        (if sequence' then [(R0, seedRegister R0), (R1, seedRegister R1)]
         else [(R0, (rowClass row `shiftL` 16) .|. rowSlot row), (R1, if caseOp one == Create then requestBase else rowMode row)])
          ++ [(R2, seedRegister R2), (R3, seedRegister R3)]
          ++ [(register, seedRegister register) | register <- [R4 .. R12]]
          ++ [(Sp, stackPointer), (Lr, exitAddress), (Cpsr, rowCpsr row)]
    , caseExpectedStatus = if entersTask (caseOp one) then StopAddress else Returned
    , caseExpectedRegisters =
        (R0, expectedResult facts mode role (caseOp one) row)
          : [(register, seedRegister register) | register <- keptRegisters (caseOp one)]
          ++ [(Sp, finalSp (caseOp one) row)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = cp14Identity domain
    , caseKernel = Just (KernelCase plainLimit stop (Just 0x8000_1234) (Just cpacr) (Just fpexc) [R1, R2, R3, R12, Lr, Cpsr] stacks Nothing Nothing)
    }
  where
    row = caseRow one
    sequence' = sequenceOp (caseOp one)
    -- The dispatched task finds the VFP disabled whatever the previous task left enabled.
    (cpacr, fpexc) = if caseOp one == CreatePrepareSelect then (0x00f0_0000, 0x4000_0000) else (0, 0)
    stacks = if caseOp one == CreatePrepareSelect then map stack [(stackBase, stackBase + stackSize), (rowStackBase row, rowStackBase row + taskStackBytes)] else []
    stack (low, high) = either error id (mkStackContext (GuestAddress (fromIntegral low)) (GuestAddress (fromIntegral high)))
    taskStackBytes = 0x108
    stop = if entersTask (caseOp one) then Just (GuestAddress (fromIntegral taskEntry)) else Nothing
    entry
      | sequence' = driverEntry
      | caseOp one == Create = createAddress domain
      | otherwise = deleteAddress domain
    pages = progressPages domain
    (bankBase, bankBytes) = stagedBank staged
    loader = case role of
      Stock -> imageBytes stockImage
      Owned -> stagedLoader staged
    codeRegions =
      mkRegion (RegionId "code") (GuestAddress (fromIntegral (imageBase stockImage))) (B.length loader) ReadExecute loader
        : case role of
          Stock -> []
          Owned ->
            [ mkRegion (RegionId "bank") (GuestAddress (fromIntegral bankBase)) (B.length bankBytes) ReadExecute bankBytes
            , mkRegion (RegionId pageRegionName) (GuestAddress (fromIntegral (fst pages))) (fromIntegral (snd pages)) ReadWrite (B.replicate (fromIntegral (snd pages)) 0)
            ] ++ [mkRegion (RegionId ("bank-" ++ show address)) (GuestAddress (fromIntegral address)) (B.length bytes) ReadExecute bytes | (address, bytes) <- maybeToList (stagedInterruptBank staged) ++ sequenceBanks staged]
    initial = initialWords facts domain row
    region name base size = mkRegion (RegionId name) (GuestAddress (fromIntegral base)) (fromIntegral size) ReadWrite (overlay base size initial)
    dataRegions' =
      [ region "definitions" (definitionBase facts domain) (definitionRegionSize facts)
      , region "tasks" (taskBase facts domain) (taskRegionSize facts)
      , region "map" (creationIdBase facts domain) (creationIdRegionSize facts)
      , region "request" requestBase 0x18
      , mkRegion (RegionId "stack") (GuestAddress (fromIntegral stackBase)) (fromIntegral stackSize) ReadWrite (B.replicate (fromIntegral stackSize) 0)
      , mkRegion (RegionId "exit") (GuestAddress (fromIntegral exitAddress)) 0x10 ReadExecute (B.replicate 0x10 0)
      ]
    driver = driverWords facts domain (caseOp one) row
    driverRegion =
      overlay driverBase 0x100 ([(acquireStub, 0xe3a00000), (acquireStub + 4, 0xe12fff1e), (releaseStub, 0xe12fff1e), (taskEntry, 0xe12fff1e)]
        ++ zip [driverEntry, driverEntry + 4 ..] driver)
    sequenceRegions =
      [ region' | sequence'
      , region' <-
          [ mkRegion (RegionId "driver") (GuestAddress (fromIntegral driverBase)) 0x100 ReadExecute driverRegion
          , mkRegion (RegionId "kernel") (GuestAddress (fromIntegral (dataAddress domain kernelBase))) (fromIntegral kernelBytes) ReadWrite (overlay (dataAddress domain kernelBase) kernelBytes (kernelWords facts domain (caseOp one)))
          , mkRegion (RegionId "queues") (GuestAddress (fromIntegral queuesBase)) (fromIntegral queuesBytes) ReadWrite (overlay queuesBase queuesBytes queueWords)
          ] ++ [mkRegion (RegionId "task-stack") (GuestAddress (fromIntegral (rowStackBase row))) (fromIntegral taskStackBytes) ReadWrite (B.replicate (fromIntegral taskStackBytes) 0) | not (null stacks)]
      ]
    maskSave = dfMaskSave (domainFacts facts domain)
    entries = case role of
      Stock -> [(createAddress domain, createExtent domain), (deleteAddress domain, deleteExtent domain)]
      Owned -> [(createAddress domain, 4), (deleteAddress domain, 4)]
          ++ [(address, size) | (_, address, size) <- symbols, address >= bankBase, address < bankBase + fromIntegral (B.length bankBytes)]
          ++ [(address, fromIntegral (B.length bytes)) | (address, bytes) <- maybeToList (stagedInterruptBank staged)]
    functions = sortOn fst (entries ++ [(maskSave, 0x68)] ++ concat [sequenceFunctions domain role staged (4 * length driver) | sequence'])

caseFor :: Facts -> Mode -> Domain -> Role -> Image -> Image -> [(String, Word32, Word32)] -> Case -> CaseSpec
caseFor facts mode domain role stockImage ownedImage symbols one = case modeStaged mode of
  Just staged -> stagedCaseFor facts mode domain role stockImage staged symbols one
  Nothing -> nativeCaseFor facts mode domain role stockImage ownedImage symbols one

nativeCaseFor :: Facts -> Mode -> Domain -> Role -> Image -> Image -> [(String, Word32, Word32)] -> Case -> CaseSpec
nativeCaseFor facts mode domain role stockImage ownedImage symbols one =
  CaseSpec
    { caseId = caseName one ++ "-" ++ domainLabel domain
    , caseProvenance = "X-M1 1.50 task-record stock ABI, x70view 55436fc85c0560dd252b0410af6f2427fe198cd3; synthetic C/T/map state"
    , caseExclusion = "Synthetic task tables and request record; no scheduler, object queue or stack-check consumer."
    , caseEntry = GuestAddress (fromIntegral entry)
    , caseExit = GuestAddress (fromIntegral exitAddress)
    , caseRegions =
        [ mkRegion (RegionId "code") (GuestAddress (fromIntegral codeBase)) (B.length codeBytes) ReadExecute codeBytes
        ] ++ maskRegions ++
        [ mkRegion (RegionId "definitions") (GuestAddress (fromIntegral definitionsBase)) (fromIntegral definitionsSize) ReadWrite (overlay definitionsBase definitionsSize (initialWords facts domain (caseRow one)))
        , mkRegion (RegionId "tasks") (GuestAddress (fromIntegral tasksBase)) (fromIntegral tasksSize) ReadWrite (overlay tasksBase tasksSize (initialWords facts domain (caseRow one)))
        , mkRegion (RegionId "map") (GuestAddress (fromIntegral mapBase)) (fromIntegral mapSize) ReadWrite (overlay mapBase mapSize (initialWords facts domain (caseRow one)))
        , mkRegion (RegionId "request") (GuestAddress (fromIntegral requestBase)) 0x18 ReadWrite (overlay requestBase 0x18 (initialWords facts domain (caseRow one)))
        , mkRegion (RegionId "stack") (GuestAddress (fromIntegral stackBase)) (fromIntegral stackSize) ReadWrite (B.replicate (fromIntegral stackSize) 0)
        , mkRegion (RegionId "exit") (GuestAddress (fromIntegral exitAddress)) 0x10 ReadExecute (B.replicate 0x10 0)
        ]
    , caseFunctions = functions
    , caseInitial =
        [ (R0, (rowClass row `shiftL` 16) .|. rowSlot row)
        , (R1, if caseOp one == Create then requestBase else rowMode row)
        , (R2, seedRegister R2)
        , (R3, seedRegister R3)
        ]
          ++ [(register, seedRegister register) | register <- [R4 .. R12]]
          ++ [(Sp, stackPointer), (Lr, exitAddress), (Cpsr, rowCpsr row)]
    , caseExpectedStatus = Returned
    , caseExpectedRegisters =
        (R0, expectedResult facts mode role (caseOp one) row)
          : [(register, seedRegister register) | register <- [R4 .. R11]]
          ++ [(Sp, stackPointer)]
    , caseExpectedMemory = []
    , caseIgnoredMemory = []
    , caseCp14Identity = Nothing
    , caseKernel = Just (KernelCase plainLimit Nothing (Just 0x8000_1234) (Just 0) (Just 0) [R1, R2, R3, R12, Lr, Cpsr] [] Nothing Nothing)
    }
  where
    row = caseRow one
    d = factsDefinition facts
    t = factsTask facts
    domainWords = domainFacts facts domain
    stockEntry = case caseOp one of
      Create -> createAddress domain
      _ -> deleteAddress domain
    stockExtent = case caseOp one of
      Create -> createExtent domain
      _ -> deleteExtent domain
    ownedEntry = case [address | (name, address, _) <- symbols, name == ownedName] of
      (address : _) -> address
      [] -> error ("owned symbol missing: " ++ ownedName)
    ownedName = if caseOp one == Create then "xm1_rtos_task_create" else "xm1_rtos_task_delete"
    entry = case role of
      Stock -> stockEntry
      Owned -> if aggregate then stockEntry else ownedEntry
    (codeBase, codeBytes) = case role of
      Stock -> (stockEntry, slice (imageBase stockImage) (imageBytes stockImage) stockEntry stockExtent)
      Owned | aggregate -> (imageBase stockImage, aggregateBytes)
      Owned -> (imageBase ownedImage, imageBytes ownedImage)
    maskSave = dfMaskSave domainWords
    maskBytes = slice (imageBase stockImage) (imageBytes stockImage) maskSave 0x68
    aggregate = any (\(name, _, _) -> "xm1_platform_veneer_" `isPrefixOf` name) symbols
    aggregateBytes =
      let image = Agg.AggregateImage (imageBase ownedImage) (imageBytes ownedImage)
          carrier = Agg.AggregateSymbol "effective-carrier" (imageBase ownedImage) (fromIntegral (B.length (imageBytes ownedImage)))
       in either error id (Agg.installSymbol (imageBase stockImage) (imageBytes stockImage) image carrier)
    maskRegions = [mkRegion (RegionId "mask") (GuestAddress (fromIntegral maskSave)) 0x68 ReadExecute maskBytes | role == Stock || not aggregate]
    definitionsBase = definitionBase facts domain
    definitionsSize = definitionRegionSize facts
    tasksBase = taskBase facts domain
    tasksSize = taskRegionSize facts
    mapBase = creationIdBase facts domain
    mapSize = creationIdRegionSize facts
    functions = case role of
      Stock ->
        [ (GuestAddress (fromIntegral stockEntry), stockExtent)
        , (GuestAddress (fromIntegral maskSave), 0x68)
        ]
      Owned | aggregate ->
        [(GuestAddress (fromIntegral address), size) | (address, size) <- admitted]
      Owned ->
        [(GuestAddress (fromIntegral address), size) | (_, address, size) <- symbols]
          ++ [(GuestAddress (fromIntegral maskSave), 0x68)]
    executable =
      [(address, size) | (_, address, size) <- symbols, size > 0]
        ++ [(Agg.placementAddress placement, Agg.placementBytes placement)
           | placement <- imagePlacements ownedImage
           , Agg.placementBytes placement > 0
           , ".text." `isPrefixOf` Agg.placementSection placement
           ]
    allocated =
      [(address, size) | (_, address, size) <- symbols, size > 0]
        ++ [(Agg.placementAddress placement, Agg.placementBytes placement)
           | placement <- imagePlacements ownedImage
           , Agg.placementBytes placement > 0
           ]
    overlaps (address, size) (other, bytes) =
      toInteger address < toInteger other + toInteger bytes
        && toInteger other < toInteger address + toInteger size
    preserved = [extent | extent <- [(maskSave, 0x68)], not (any (overlaps extent) allocated)]
    admitted = concatMap splitAtEntries (merge (sortOn fst (executable ++ preserved)))
    merge [] = []
    merge ((address, size) : rest) = extend address (address + size) rest
    extend address top [] = [(address, top - address)]
    extend address top remaining@((next, size) : rest)
      | next < top = extend address (max top (next + size)) rest
      | otherwise = (address, top - address) : merge remaining
    publicEntries = sort (nub [address | (name, address, size) <- symbols, size > 0, "xm1_platform_veneer_" `isPrefixOf` name])
    splitAtEntries (address, size) =
      let boundaries = address : [entryAddress | entryAddress <- publicEntries, address < entryAddress, entryAddress < address + size] ++ [address + size]
       in [(low, high - low) | (low, high) <- zip boundaries (drop 1 boundaries)]
    _unused = (d, t)

parseOwnedSymbols :: FilePath -> IO [(String, Word32, Word32)]
parseOwnedSymbols path = do
  rows <- lines <$> readFile path
  pure
    [ (name, address, size)
    | line <- rows
    , [addressText, sizeText, kind, name] <- [words line]
    , kind `elem` ["T", "t"]
    , Just address <- [parseWord32 addressText]
    , Just size <- [parseWord32 sizeText]
    , size > 0
    ]

runDomain
  :: FilePath
  -> FilePath
  -> FilePath
  -> Facts
  -> Mode
  -> Domain
  -> Image
  -> Image
  -> [(String, Word32, Word32)]
  -> IO ([CaseRun], [ControlRun])
runDomain runner cacheRoot directory facts mode domain stockImage ownedImage symbols = do
  (coreRuns, coreControls) <- runCohort "core" (filter ((== "core") . cohortOf) selected) directory
  (smokeRuns, smokeControls) <- runCohort "smoke" (filter ((== "smoke") . cohortOf) selected) (directory </> "smoke")
  pure (coreRuns ++ smokeRuns, coreControls ++ smokeControls)
  where
    selected = modeCases mode facts domain
    runCohort cohort chosen base = do
      let stockSpecs = map (caseFor facts mode domain Stock stockImage ownedImage symbols) chosen
          ownedSpecs = map (caseFor facts mode domain Owned stockImage ownedImage symbols) chosen
      stockBatch <- writeBatch (base </> "stock") stockSpecs
      ownedBatch <- writeBatch (base </> "owned") ownedSpecs
      (stockReuse, stockRaw) <- cachedObservedBatch cacheRoot runner stockBatch
      (ownedReuse, ownedRaw) <- cachedObservedBatch cacheRoot runner ownedBatch
      let reference = M.fromList [(caseIdText ident, observation) | (ident, observation) <- stockRaw]
          subject = M.fromList [(caseIdText ident, observation) | (ident, observation) <- ownedRaw]
      results <- forM chosen $ \one -> do
        let ident = caseName one ++ "-" ++ domainLabel domain
            stock = M.lookup ident reference
            owned = M.lookup ident subject
            checks role observation = map (check facts domain one observation) (checksFor facts domain role one)
            expectedStatus = if entersTask (caseOp one) then StopAddress else Returned
            statusCheck observation
              | nativeStatus observation == expectedStatus = Right ()
              | otherwise = Left ("status " ++ runnerStatusLabel (nativeStatus observation))
            errors role observation = statusCheck observation : checks role observation
            equalDifferences stock' owned' = case caseKind one of
              Equal -> regionDifferences (comparedRegions one) stock' owned'
              Repair _ -> []
            run =
              CaseRun
                { caseDomain = domain
                , runCohort = cohort
                , runName = caseName one
                , runKind = caseKind one
                , runChecks = case (stock, owned) of
                    (Just stock', Just owned') ->
                      [ ("stock: " ++ describe check', either (const False) (const True) (check facts domain one stock' check'))
                      | check' <- checksFor facts domain Stock one
                      ]
                        ++ [ ("owned: " ++ describe check', either (const False) (const True) (check facts domain one owned' check'))
                           | check' <- checksFor facts domain Owned one
                           ]
                    _ -> []
                , runDifferences = case (stock, owned) of
                    (Just stock', Just owned') ->
                      ["stock: " ++ message | message <- lefts (errors Stock stock')]
                        ++ ["owned: " ++ message | message <- lefts (errors Owned owned')]
                        ++ equalDifferences stock' owned'
                    (Nothing, _) -> ["stock case did not run"]
                    (_, Nothing) -> ["owned case did not run"]
                , runReuse = (stockReuse, ownedReuse)
                }
            controls = case (stock, owned) of
              (Just stock', Just owned') -> controlRuns facts mode domain cohort one stock' owned'
              _ -> []
        pure (run, controls)
      pure (map fst results, concatMap snd results)

lefts :: [Either a b] -> [a]
lefts values = [value | Left value <- values]

controlRuns :: Facts -> Mode -> Domain -> String -> Case -> NativeObservation -> NativeObservation -> [ControlRun]
controlRuns facts mode domain cohort one stock owned =
  [ ControlRun cohort "cpsr-i" (caseName one) (refused (CpsrControlIs expected) (mutateCpsr (`xor` 0x80) owned))
  , ControlRun cohort "cpsr-f" (caseName one) (refused (CpsrControlIs expected) (mutateCpsr (`xor` 0x40) owned))
  , ControlRun cohort "caller-sp" (caseName one) (refused (RegisterIs Sp stackPointer) (mutateRegister Sp (+ 1) owned))
  , ControlRun cohort "caller-r4" (caseName one) (refused (RegisterIs R4 (seedRegister R4)) (mutateRegister R4 (+ 1) owned))
  , ControlRun cohort "status" (caseName one) (refused (RegisterIs R0 (expectedResult facts mode Owned (caseOp one) (caseRow one))) (mutateRegister R0 (+ 1) owned))
  ]
    ++ [ ControlRun cohort ("unchanged-" ++ region) (caseName one) (refused (RegionsUnchanged [region]) (mutateRegion region owned))
       | region <- declaredRegions
       ]
    ++ [ ControlRun cohort "equal-definitions" (caseName one) (not (null (regionDifferences ["definitions"] stock (mutateRegion "definitions" owned))))
       | caseKind one == Equal
       ]
    ++ [ ControlRun cohort "dmb" (caseName one) (refused (DmbBeforeWrite address) (mutateBarriers owned))
       | DmbBeforeWrite address <- caseOwnedOnlyChecks one
       ]
  where
    expected = exitCpsr (caseOp one) (caseRow one)
    refused check' mutated = case check facts domain one mutated check' of
      Left _ -> True
      Right () -> False
    declaredRegions = [region | RegionsUnchanged regions <- checksFor facts domain Owned one, region <- regions]
    mutateCpsr change observation = observation {nativeRegisters = M.adjust change Cpsr (nativeRegisters observation)}
    mutateRegister register change observation = observation {nativeRegisters = M.adjust change register (nativeRegisters observation)}
    mutateRegion region observation =
      observation
        { nativeMemory =
            [ (ident, if regionName ident == region then flipHead bytes else bytes)
            | (ident, bytes) <- nativeMemory observation
            ]
        }
    flipHead bytes = case B.uncons bytes of
      Just (first, rest) -> B.cons (first `xor` (0xff :: Word8)) rest
      Nothing -> bytes
    mutateBarriers observation =
      observation
        { nativeKernel =
            fmap
              (\kernel -> kernel {observedOrder = fmap (map replace) (observedOrder kernel)})
              (nativeKernel observation)
        }
    replace (OrderedBarrier Dmb) = OrderedBarrier Dsb
    replace other = other
