{-# LANGUAGE LambdaCase #-}
{-# LANGUAGE OverloadedStrings #-}
-- | Bounds owned frames and direct or declared indirect calls.
module EngineStack
  ( StackBudget (..)
  , taskOneBudget
  , StackReport (..)
  , StackRefusal (..)
  , stackDepth
  , StackPath (..)
  , StackFrame (..)
  , stackPath
  , stackDirectPaths
  , RegisterSite (..)
  , StackTarget (..)
  , StackTable
  , stackTable
  , parseStackTable
  , stackPathWithTable
  , stackInventory
  , StackInventory (..)
  , DirectSite (..)
  , stackEdges
  , StackImage (..)
  , StackEntry (..)
  , stackLinkedPaths
  , stackLinkedInventory
  , StackClosure (..)
  , stackClosure
  , checkEngineStack
  , checkTaskOneStack
  ) where

import qualified A32
import qualified ArmElf as ELF
import Control.Monad (foldM, guard, unless, when)
import Data.Aeson (Value, withObject, (.:), (.:?), (.!=))
import Data.Aeson.Types (Parser)
import qualified Data.Aeson.KeyMap as KM
import Data.Bits (complement, shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import Data.List (find, isInfixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import qualified StackWalk as W
import qualified T32

-- | Bytes of task 1's stack below `0xbf95c8`'s entry and the part of them kept for stock.
data StackBudget = StackBudget
  { -- | Stack bytes below `0xbf95c8`'s entry.
    budgetHeadroom :: Word32
  , -- | Bytes kept for the stock functions the bank and the engine call.
    budgetStockMargin :: Word32
  }
  deriving (Eq, Show)

-- | Task 1's stack is `0xc00` bytes (task identity `stack` of
-- `private-data/scratch/ControllerStrategy/picker-runs-2/picker-15-owned-2/e2e-modal-observation.json`,
-- E-RECOVERY-MAINUI-CREATE-150): `[0x00a4c200, 0x00a4ce00)` in the stock image, 0x1000 lower in a bank that takes
-- task 43's stack from the heap; the pair checks read it from the task records. In the stock image the ten
-- menu-oracle receipts enter `0xbfa234` from `0xbf95d4` with sp `0x00a4cc68`, so `0xbf95c8` is entered at
-- `0x00a4cc78`: 2680 bytes above the stack's low end. The deepest traced stock site under `0xbf95c8` in those
-- receipts is 248 bytes below its entry (`0xd52684`); the margin keeps four times that for stock callees.
taskOneBudget :: StackBudget
taskOneBudget = StackBudget 2680 1024

data StackReport = StackReport
  { -- | `rb_menu_engine_apply`'s depth on the engine stack.
    reportEngine :: Word32
  , -- | `__rb_menu_engine_stack_top - __rb_menu_engine_stack_limit`.
    reportEngineStack :: Word32
  , -- | `__rb_menu_engine_stack_limit - __rb_menu_engine_stack_bottom`.
    reportBand :: Word32
  , -- | The largest frame on the engine's deepest path.
    reportLargestFrame :: Word32
  , -- | `rb_modal_entry`'s depth on task 1.
    reportModal :: Word32
  , -- | Bytes `rb_menu_engine_entry` reserves on task 1 before it switches stacks.
    reportWrapper :: Word32
  , -- | Task 1's headroom less the stock margin.
    reportTaskOneLimit :: Word32
  }
  deriving (Eq, Show)

data StackRefusal
  = InstructionRefused Word32 W.Refused
  | Recursion Word32
  | MissingExtent Word32 Word32
  | DepthOverflow Word32
  | MissingRoot String
  | UndeclaredTransfer RegisterSite
  | InvalidTransferRow String Word32
  | AmbiguousTransferRow Word32
  | InvalidStackSwitch String Word32
  | InvalidRetainedTarget Word32
  | -- | A function whose symbol and mapping symbols name different instruction sets.
    InstructionSetMismatch Word32
  | UnboundedRetainedCall Word32
  deriving (Eq, Show)

data Function = Function {functionName :: String, functionThumb :: Bool, functionStart :: Word32, functionEnd :: Word32}

data Mapping = ArmCode | ThumbCode | MappedData deriving (Eq)

data Step = Step
  { stepAddress :: Word32
  , stepBytes :: Word32
  , stepWord :: Word32
  , stepThumb :: Bool
  , stepInstruction :: A32.Instruction
  }

data StackFrame = StackFrame
  { frameSymbol :: String
  , frameEntry :: Word32
  , frameBytes :: Word32
  }
  deriving (Eq, Show)

data StackPath = StackPath
  { pathBytes :: Word32
  , pathFrames :: [StackFrame]
  }
  deriving (Eq, Show)

data RegisterSite = RegisterSite
  { transferSymbol :: String
  , transferOffset :: Word32
  , transferAddress :: Word32
  , transferWord :: Word32
  , transferRegister :: A32.Reg
  , transferLinks :: Bool
  }
  deriving (Eq, Show)

data StackTarget = OwnedTarget String | RetainedTarget Word32 deriving (Eq, Ord, Show)
data StackSwitch = StackSwitch String Word32 Word32 deriving Show
data RetainedBudget = DefaultReserve Word32 | RequireRetainedBounds deriving (Eq, Show)

data StackTable = StackTable RetainedBudget [(String, Word32, [StackTarget])] [StackSwitch] (M.Map Word32 Word32) deriving Show

stackTable :: Word32 -> [(String, Word32, String, [StackTarget])] -> Either String StackTable
stackTable = checkedStackTable . DefaultReserve

checkedStackTable :: RetainedBudget -> [(String, Word32, String, [StackTarget])] -> Either String StackTable
checkedStackTable reserve rows = do
  let keys = [(symbol, offset) | (symbol, offset, _, _) <- rows]
  unless (length keys == S.size (S.fromList keys)) (Left "duplicate indirect stack site")
  entries <- mapM (\(symbol, offset, evidence, targets) -> do
    unless (not (null symbol) && offset `mod` 2 == 0 && any (`notElem` (" \t\r\n" :: String)) evidence
      && length targets == S.size (S.fromList targets)) (Left "invalid indirect stack row")
    unless (reserve /= DefaultReserve 0 || all (\case OwnedTarget _ -> True; RetainedTarget _ -> False) targets)
      (Left "retained indirect target needs a positive reserve")
    pure (symbol, offset, targets)) rows
  pure (StackTable reserve entries [] M.empty)

-- | A null retained reserve requires an explicit bound at every reachable retained target.
parseStackTable :: Value -> Parser StackTable
parseStackTable = withObject "stack table" $ \o -> do
  schema <- o .: "schema"
  unless (schema == (1 :: Int)) (fail "unsupported stack table schema")
  reserve <- maybe RequireRetainedBounds DefaultReserve <$> o .: "retained_reserve"
  rows <- mapM (withObject "stack site" $ \row ->
    (,,,) <$> row .: "symbol" <*> row .: "offset" <*> row .: "evidence"
      <*> (row .: "targets" >>= mapM parseTarget)) =<< o .: "sites"
  switches <- mapM (withObject "stack switch" $ \row -> do
    evidence <- row .: "evidence" :: Parser String
    unless (any (`notElem` (" \t\r\n" :: String)) evidence) (fail "stack switch needs evidence")
    StackSwitch <$> row .: "symbol" <*> row .: "offset" <*> row .: "word") =<< (o .:? "switches" .!= [])
  bounds <- mapM (withObject "retained bound" $ \row -> do
    evidence <- row .: "evidence" :: Parser String
    unless (any (`notElem` (" \t\r\n" :: String)) evidence) (fail "retained bound needs evidence")
    (,) <$> row .: "target" <*> row .: "bytes") =<< (o .:? "retained_bounds" .!= [])
  unless (length bounds == M.size (M.fromList bounds)) (fail "duplicate retained bound")
  StackTable budget transfers_ _ _ <- either fail pure (checkedStackTable reserve rows)
  pure (StackTable budget transfers_ switches (M.fromList bounds))
  where
    parseTarget = withObject "stack target" $ \o -> case KM.keys o of
      ["owned"] -> OwnedTarget <$> o .: "owned"
      ["retained"] -> RetainedTarget <$> o .: "retained"
      _ -> fail "stack target needs exactly one owned symbol or retained address"

data Analysis = Bound (Maybe StackTable) | Inventory (Maybe StackTable)
data Edge = OwnedEdge Function | RetainedEdge Word32

data DirectSite = DirectSite
  { directAddress :: Word32
  , directTarget :: Word32
  }
  deriving (Eq, Ord, Show)

data StackInventory = StackInventory
  { inventoryRegisters :: [RegisterSite]
  , inventoryDirect :: [DirectSite]
  , inventoryThumb :: [String] -- ^ The Thumb functions reached.
  }
  deriving (Eq, Show)

data StackImage = StackImage ELF.Elf (Word32 -> Bool)

data StackEntry = StackEntrySymbol String | StackEntryAddress Word32

stackDepth :: ELF.Elf -> (Word32 -> Bool) -> String -> Either StackRefusal Word32
stackDepth elf inRuntime root = pathBytes <$> stackPath elf inRuntime root

stackPath :: ELF.Elf -> (Word32 -> Bool) -> String -> Either StackRefusal StackPath
stackPath elf inRuntime root = analyzedPath <$> analyzeStack [StackImage elf inRuntime] (Bound Nothing) (StackEntrySymbol root)

stackDirectPaths :: [StackImage] -> [StackEntry] -> [Either StackRefusal StackPath]
stackDirectPaths images = map (fmap analyzedPath . analyzeStack images (Bound Nothing))

stackPathWithTable :: ELF.Elf -> (Word32 -> Bool) -> StackTable -> String -> Either StackRefusal StackPath
stackPathWithTable elf inRuntime table root =
  analyzedPath <$> analyzeStack [StackImage elf inRuntime] (Bound (Just table)) (StackEntrySymbol root)

-- | The deepest path from `root`, the own frame of every owned function it reaches and every retained target it
-- calls.
stackClosure :: ELF.Elf -> (Word32 -> Bool) -> StackTable -> String -> Either StackRefusal StackClosure
stackClosure elf inRuntime table root = do
  analyzed <- analyzeStack [StackImage elf inRuntime] (Bound (Just table)) (StackEntrySymbol root)
  pure (StackClosure (analyzedPath analyzed) (analyzedFrames analyzed) (analyzedRetained analyzed))

stackInventory :: ELF.Elf -> (Word32 -> Bool) -> Maybe StackTable -> String -> Either StackRefusal [RegisterSite]
stackInventory elf inRuntime table root =
  inventoryRegisters <$> stackEdges elf inRuntime table root

stackEdges :: ELF.Elf -> (Word32 -> Bool) -> Maybe StackTable -> String -> Either StackRefusal StackInventory
stackEdges elf inRuntime table root =
  analyzedInventory <$> analyzeStack [StackImage elf inRuntime] (Inventory table) (StackEntrySymbol root)

stackLinkedPaths :: [StackImage] -> StackTable -> [StackEntry] -> [Either StackRefusal StackPath]
stackLinkedPaths images table = map (fmap analyzedPath . analyzeStack images (Bound (Just table)))

stackLinkedInventory :: [StackImage] -> Maybe StackTable -> [StackEntry] -> [Either StackRefusal StackInventory]
stackLinkedInventory images table = map (fmap analyzedInventory . analyzeStack images (Inventory table))

data StackClosure = StackClosure
  { closurePath :: StackPath
  , closureFrames :: [StackFrame]
  , closureRetained :: [Word32]
  }
  deriving (Eq, Show)

data Analyzed = Analyzed
  { analyzedPath :: StackPath
  , analyzedInventory :: StackInventory
  , analyzedFrames :: [StackFrame]
  , analyzedRetained :: [Word32]
  }

analyzeStack :: [StackImage] -> Analysis -> StackEntry -> Either StackRefusal Analyzed
analyzeStack images mode root = do
  let functions =
        [ Function (ELF.symbolName symbol) (testBit (ELF.symbolValue symbol) 0) start (start + ELF.symbolSize symbol)
        | StackImage elf inside <- images, symbol <- ELF.elfSymbols elf
        , ELF.symbolKind symbol == ELF.FunctionSymbol, ELF.symbolSize symbol > 0, inside (ELF.symbolValue symbol)
        , let start = ELF.symbolValue symbol .&. complement 1 ]
      byStart = M.fromList [(functionStart function, function) | function <- functions]
      mappings = [(indexedWords elf, inside, M.fromList
        [(ELF.symbolValue symbol, kind)
        | symbol <- ELF.elfSymbols elf, Just kind <- [lookup (take 2 (ELF.symbolName symbol)) [("$a", ArmCode), ("$t", ThumbCode), ("$d", MappedData)]]])
        | StackImage elf inside <- images]
      inRuntime address = any (\(_, inside, _) -> inside address) mappings
      wordAt address = case [word | (readWord, _, _) <- mappings, Just word <- [readWord address]] of
        [word] -> Just word
        _ -> Nothing
      owner target = case M.lookup target byStart of
        Just function -> Just function
        Nothing -> find (\function -> functionStart function <= target && target < functionEnd function) functions
      rawCode function = concat [steps readWord mapping T32.outsideIt (functionStart function) | (readWord, inside, mapping) <- mappings, inside (functionStart function)]
        where
          steps readWord mapping state address
            | address >= functionEnd function = []
            | otherwise = case maybe (if functionThumb function then ThumbCode else ArmCode) snd (M.lookupLE address mapping) of
                MappedData -> steps readWord mapping T32.outsideIt (address + if functionThumb function then 2 else 4)
                ArmCode
                  | address + 4 > functionEnd function -> []
                  | otherwise -> [Step address 4 word False (A32.decode address word) | Just word <- [readWord address]]
                      ++ steps readWord mapping T32.outsideIt (address + 4)
                ThumbCode -> case half address of
                  Nothing -> [Step address 2 0 True (A32.Rejected A32.Unadmitted)]
                  Just first
                    | T32.wide first && address + 4 > functionEnd function -> [Step address 2 first True (A32.Rejected A32.Unadmitted)]
                    | otherwise ->
                        let (T32.Decoded bytes word instruction, next) = T32.decode state address first (maybe 0 id (half (address + 2)))
                        in Step address bytes word True instruction : steps readWord mapping next (address + bytes)
            where
              -- A section may end on a halfword; its last one is read through the word that ends there.
              half at = case readWord (at .&. complement 3) of
                Just word -> Just ((word `shiftR` (8 * fromIntegral (at .&. 2))) .&. 0xffff)
                Nothing -> (`shiftR` 16) <$> readWord (at - 2)
      -- Every Thumb instruction of a walked function decodes, and its symbol and mapping symbols agree.
      decodes code function
        | mismatched = Left (InstructionSetMismatch (functionStart function))
        | otherwise = case [(stepAddress step, reason) | step <- code function, stepThumb step, W.Refuse reason <- [stepEffect step], reason `elem` [W.UnadmittedEncoding, W.FloatingPoint]] of
            (address, reason) : _ -> Left (InstructionRefused address reason)
            [] -> Right ()
        where
          marked = [snd <$> M.lookupLE (functionStart function) mapping | (_, inside, mapping) <- mappings, inside (functionStart function)]
          mismatched
            | functionThumb function = marked /= [Just ThumbCode]
            | otherwise = Just ThumbCode `elem` marked
      reachableCode switchSites function
        | S.null switchSites = rawCode function
        | otherwise = M.elems (visit M.empty [functionStart function])
        where
          stepsByPc = M.fromList [(stepAddress step, step) | step <- rawCode function]
          visit seen [] = seen
          visit seen (pc:rest)
            | S.member pc switchSites || M.member pc seen = visit seen rest
            | otherwise = case M.lookup pc stepsByPc of
                Nothing -> visit seen rest
                Just step ->
                  let after = pc + stepBytes step : rest
                      fallThrough cond = if cond == A32.Cond 14 then rest else after
                      successors = case stepInstruction step of
                        A32.Branch cond False target -> target : fallThrough cond
                        A32.BranchExchange cond False _ -> fallThrough cond
                        _ -> case stepEffect step of
                          W.Return cond _ -> fallThrough cond
                          W.Stop -> rest
                          _ -> after
                  in visit (M.insert pc step seen) successors
      transfers code function =
        [ RegisterSite (functionName function) (stepAddress step - functionStart function) (stepAddress step) (stepWord step) register links
        | null (thunkTargets code function), step <- code function, Just (register, links) <- [registerTransfer (stepInstruction step)] ]
      thunkTargets code function = [target | "LongThunk_" `isInfixOf` functionName function, Just target <- [longThunk (map stepInstruction (code function))]]
      named name = case [function | function <- functions, functionName function == name] of
        [function] -> Right function
        _ -> Left (MissingRoot name)
      ownedEdge address target = OwnedEdge <$> maybe (Left (MissingExtent address target)) Right (owner target)
      directEdge (address, target) = ownedEdge address target
      fixedTarget address
        | inRuntime pc = Just pc
        | otherwise = do
            word <- wordAt pc
            case A32.decode pc word of
              A32.Branch (A32.Cond 14) False target | inRuntime target -> Just target
              _ -> Nothing
        where pc = address .&. 0xbfffffff
      -- A retained address outside every owned function, or at the start of one, whose word branches into the
      -- runtime is a published veneer, charged as owned code.
      veneerEdge address = do
        let pc = address .&. 0xbfffffff
        guard (maybe True ((== pc) . functionStart) (owner pc))
        word <- wordAt pc
        target <- case A32.decode pc word of
          A32.Branch (A32.Cond 14) False target | inRuntime target -> Just target
          _ -> Nothing
        pure (maybe (ownedEdge address target) (Right . OwnedEdge) (M.lookup pc byStart))
      declaredTarget (RetainedTarget address)
        | address == 0 || address `mod` 4 /= 0 = Left (InvalidRetainedTarget address)
        | Just edge <- veneerEdge address = edge
        | fixedTarget address == Nothing = Right (RetainedEdge address)
        | otherwise = Left (InvalidRetainedTarget address)
      declaredTarget (OwnedTarget name) = OwnedEdge <$> named name
      resolveRow byPc (name, offset, targets) = do
        function <- named name
        site <- maybe (Left (InvalidTransferRow name offset)) Right (find ((== offset) . transferOffset) (transfers rawCode function))
        let address = transferAddress site
        when (M.member address byPc) (Left (AmbiguousTransferRow address))
        edges <- mapM declaredTarget targets
        pure (M.insert address edges byPc)
      frame code function = foldM (\depth step -> case effect code function step of
          W.Reserve amount -> pure (depth + toInteger amount)
          W.Refuse reason | reason `elem` [W.VariableReservation, W.UnaccountedSpWrite, W.FloatingPoint] ->
            Left (InstructionRefused (stepAddress step) reason)
          _ -> pure depth) 0 (code function)
      -- An SP realignment `bic sp, sp, #(2^k - 1)` drops SP by at most 2^k - 4 bytes from a
      -- word-aligned SP. `mov sp, rN` restores SP when every write of rN in the function is
      -- `mov rN, sp` or a load multiple that also loads PC.
      effect code function step = case stepInstruction step of
        A32.DataProcessing (A32.Cond 14) A32.BIC False rd rn (A32.Immediate mask)
          | rd == A32.sp && rn == A32.sp && mask >= 3 && mask .&. (mask + 1) == 0 -> W.Reserve (mask - 3)
        A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate source A32.LSL 0)
          | rd == A32.sp && savedSp code function source -> W.Neutral
        _ -> stepEffect step
      savedSp code function register = register `notElem` [A32.sp, A32.pc] && any snapshot writers && all (\w -> snapshot w || returns w) writers
        where
          writers = [stepInstruction step | step <- code function
            , register `elem` if stepThumb step then W.written (stepInstruction step) else W.writes (stepAddress step) (stepWord step)]
          snapshot instruction = case instruction of
            A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.ShiftedImmediate source A32.LSL 0) ->
              rd == register && source == A32.sp
            _ -> False
          returns instruction = case instruction of
            A32.LoadMultiple _ _ _ _ registers -> A32.pc `elem` registers
            _ -> False
      callees code function =
        [(functionStart function, target) | target <- thunkTargets code function, extended || inRuntime target] ++
        [ (stepAddress step, target)
        | step <- code function
        , Just target <- [if stepThumb step then thumbTarget (stepInstruction step) else (.&. complement 1) <$> A32.directTarget (stepAddress step) (stepWord step)]
        , extended || inRuntime target
        , let call = case stepInstruction step of A32.Branch _ linked _ -> linked; _ -> True
        , call || target < functionStart function || target >= functionEnd function ]
      table = case mode of Bound t -> t; Inventory t -> t
      strict = case mode of Bound (Just _) -> True; _ -> False
      extended = case mode of Bound Nothing -> False; _ -> True
      extendedEdge (address, target) = case fixedTarget target of
        Just owned -> ownedEdge address owned
        Nothing -> Right (RetainedEdge target)
      retainedBound address = case table of
        Just (StackTable budget _ _ bounds) -> case M.lookup address bounds of
          Just bytes -> Right bytes
          Nothing -> case budget of
            DefaultReserve bytes -> Right bytes
            RequireRetainedBounds -> Left (UnboundedRetainedCall address)
        Nothing -> Left (UnboundedRetainedCall address)
      empty = StackPath 0 []
      validateSwitches seen (StackSwitch name offset expected) = do
        function <- named name
        let address = functionStart function + offset
            invalid = Left (InvalidStackSwitch name offset)
        case find ((== address) . stepAddress) (rawCode function) of
          Just step | not (stepThumb step) && stepWord step == expected && not (S.member address seen) -> case stepInstruction step of
            A32.Load (A32.Cond 14) A32.Word _ rt _ _ _ | rt == A32.sp -> Right (S.insert address seen)
            A32.DataProcessing (A32.Cond 14) A32.MOV False rd _ (A32.Immediate _) | rd == A32.sp -> Right (S.insert address seen)
            _ -> invalid
          _ -> invalid
  byPc <- case table of
    Nothing -> Right M.empty
    Just (StackTable _ rows _ _) -> foldM resolveRow M.empty rows
  switches <- case table of
    Nothing -> Right S.empty
    Just (StackTable _ _ cuts _) -> foldM validateSwitches S.empty cuts
  entry <- case root of
    StackEntrySymbol name -> named name
    StackEntryAddress address -> maybe (Left (MissingExtent address address)) Right (fixedTarget address >>= owner)
  let active function = reachableCode (S.filter (\pc -> functionStart function <= pc && pc < functionEnd function) switches) function
  let edges function = do
        decodes active function
        direct <- mapM extendedEdge (callees active function)
        indirect <- mapM (\site -> case M.lookup (transferAddress site) byPc of
          Just targets -> Right targets
          Nothing | strict -> Left (UndeclaredTransfer site)
          Nothing -> Right []) (transfers active function)
        pure (direct ++ concat indirect)
      inventory seen [] = Right (M.elems seen)
      inventory seen (function:rest)
        | M.member (functionStart function) seen = inventory seen rest
        | otherwise = do
            next <- edges function
            inventory (M.insert (functionStart function) (StackInventory (transfers active function) directSites [functionName function | functionThumb function]) seen) ([callee | OwnedEdge callee <- next] ++ rest)
        where
          directSites = [DirectSite address target | (address, target) <- callees active function, fixedTarget target == Nothing]
      depthOf memo visiting function
        | Just depth <- M.lookup (functionStart function) memo = Right (depth, memo)
        | S.member (functionStart function) visiting = Left (Recursion (functionStart function))
        | otherwise = do
            decodes active function
            local <- frame active function
            next <- if strict then edges function else mapM directEdge (callees active function)
            (deepest, memo') <- foldM (\(best, current) edge -> do
                (path, after) <- case edge of
                  OwnedEdge callee -> depthOf current (S.insert (functionStart function) visiting) callee
                  RetainedEdge address -> do
                    bound <- retainedBound address
                    pure (StackPath bound [StackFrame "<retained reserve>" address bound], current)
                pure (if pathBytes path > pathBytes best then path else best, after)) (empty, memo) next
            let depth = local + toInteger (pathBytes deepest)
            unless (depth <= toInteger (maxBound :: Word32)) (Left (DepthOverflow (functionStart function)))
            let path = StackPath (fromInteger depth)
                  (StackFrame (functionName function) (functionStart function) (fromInteger local) : pathFrames deepest)
            pure (path, M.insert (functionStart function) path memo')
  case mode of
    Inventory _ -> do
      found <- inventory M.empty [entry]
      pure (Analyzed empty (StackInventory (concatMap inventoryRegisters found) (concatMap inventoryDirect found) (concatMap inventoryThumb found)) [] [])
    Bound _ -> do
      (path, memo) <- depthOf M.empty S.empty entry
      let reached = [function | start <- M.keys memo, Just function <- [M.lookup start byStart]]
      retained <- fmap concat $ mapM (\function -> do
        next <- if strict then edges function else mapM directEdge (callees active function)
        pure [address | RetainedEdge address <- next]) reached
      pure (Analyzed path (StackInventory [] [] []) (concatMap (take 1 . pathFrames) (M.elems memo)) (S.toList (S.fromList retained)))

indexedWords :: ELF.Elf -> Word32 -> Maybe Word32
indexedWords elf
  | disjoint = readWord
  | otherwise = ELF.wordAt elf
  where
    sections = M.fromListWith (++) [(ELF.sectionAddress s, [s]) | s <- ELF.elfSections elf
      , ELF.sectionAllocated s, ELF.sectionType s == 1, ELF.sectionSize s /= 0]
    end section = toInteger (ELF.sectionAddress section) + toInteger (ELF.sectionSize section)
    disjoint = and [length group == 1 && all ((<= toInteger next) . end) group
      | ((_, group), (next, _)) <- zip (M.toAscList sections) (drop 1 (M.toAscList sections))]
    readWord address = do
      (start, group) <- M.lookupLE address sections
      case group of
        [section]
          | toInteger address >= end section -> Nothing
          | toInteger address + 4 <= end section ->
              let at = fromIntegral (ELF.sectionOffset section + address - start)
                  byte i = fromIntegral (B.index (ELF.elfBytes elf) (at + i))
              in Just (byte 0 + (byte 1 `shiftL` 8) + (byte 2 `shiftL` 16) + (byte 3 `shiftL` 24))
        _ -> ELF.wordAt elf address

stepEffect :: Step -> W.Effect
stepEffect step
  | stepThumb step = W.thumbEffect (stepInstruction step)
  | otherwise = W.classify W.Permissive (stepAddress step) (stepWord step)

thumbTarget :: A32.Instruction -> Maybe Word32
thumbTarget instruction = case instruction of
  A32.Branch _ _ target -> Just target
  _ -> Nothing

-- | The target of a linker range or state thunk: `movw rN`, `movt rN`, `bx rN`.
longThunk :: [A32.Instruction] -> Maybe Word32
longThunk instructions = case instructions of
  [A32.MoveWide _ low bottom, A32.MoveTop _ high top, A32.BranchExchange _ False register]
    | low == high && low == register -> Just ((top `shiftL` 16 .|. bottom) .&. complement 1)
  _ -> Nothing

registerTransfer :: A32.Instruction -> Maybe (A32.Reg, Bool)
registerTransfer instruction = case instruction of
  A32.BranchExchange _ links register | links || register /= A32.lr -> Just (register, links)
  A32.DataProcessing _ A32.MOV False rd _ (A32.ShiftedImmediate register A32.LSL 0)
    | rd == A32.pc && register /= A32.lr -> Just (register, False)
  _ -> Nothing

-- | The engine stack and task 1, each against its own figure. On the engine stack,
-- `rb_menu_engine_apply`'s depth plus the stock margin fits the stack above the band, and the band
-- is at least the largest frame on that path. On task 1, the owned modal dispatcher's depth plus the
-- wrapper's frame before its switch fits the headroom less the stock margin.
checkEngineStack :: StackBudget -> ELF.Elf -> (Word32 -> Bool) -> Either String StackReport
checkEngineStack budget elf inRuntime = do
  enginePath <- either (Left . show) Right (stackPath elf inRuntime "rb_menu_engine_apply")
  (modal, wrapper) <- checkTaskOneStack budget elf inRuntime
  let symbol name = maybe (Left ("stack bound: no " ++ name)) (Right . ELF.symbolValue) (find ((== name) . ELF.symbolName) (ELF.elfSymbols elf))
  bottom <- symbol "__rb_menu_engine_stack_bottom"
  limit <- symbol "__rb_menu_engine_stack_limit"
  top <- symbol "__rb_menu_engine_stack_top"
  let margin = budgetStockMargin budget
      engine = pathBytes enginePath
      report = StackReport
        { reportEngine = engine
        , reportEngineStack = top - limit
        , reportBand = limit - bottom
        , reportLargestFrame = maximum (0 : map frameBytes (pathFrames enginePath))
        , reportModal = modal
        , reportWrapper = wrapper
        , reportTaskOneLimit = budgetHeadroom budget - margin
        }
  when (top < limit || limit < bottom) (Left "stack bound: the engine stack's symbols are out of order")
  unless (toInteger engine + toInteger margin <= toInteger (reportEngineStack report))
    (Left ("stack bound: engine " ++ show engine ++ " + stock margin " ++ show margin ++ " bytes exceed the engine stack's " ++ show (reportEngineStack report)))
  unless (reportLargestFrame report <= reportBand report)
    (Left ("stack bound: a " ++ show (reportLargestFrame report) ++ "-byte engine frame exceeds the " ++ show (reportBand report) ++ "-byte guard band"))
  pure report

-- | Task 1's figure: the owned modal dispatcher's depth and the bytes `rb_menu_engine_entry` reserves before its
-- stack switch, which together fit the headroom less the stock margin.
checkTaskOneStack :: StackBudget -> ELF.Elf -> (Word32 -> Bool) -> Either String (Word32, Word32)
checkTaskOneStack budget elf inRuntime = do
  modal <- either (Left . show) Right (stackDepth elf inRuntime "rb_modal_entry")
  wrapper <- maybe (Left "stack bound: no rb_menu_engine_entry") Right (find ((== "rb_menu_engine_entry") . ELF.symbolName) (ELF.elfSymbols elf))
    >>= wrapperFrame elf
  let margin = budgetStockMargin budget
  when (margin >= budgetHeadroom budget) (Left "stack bound: the margin exceeds the headroom")
  unless (toInteger modal + toInteger wrapper <= toInteger (budgetHeadroom budget - margin))
    (Left ("stack bound: modal dispatcher " ++ show modal ++ " + wrapper " ++ show wrapper ++ " bytes exceed task 1's " ++ show (budgetHeadroom budget - margin)))
  pure (modal, wrapper)

-- | The bytes a stack-switching wrapper reserves on its fall-through path before its first SP write
-- that is not an adjustment. Conditional branches are not followed; the wrapper's are its halts.
wrapperFrame :: ELF.Elf -> ELF.Symbol -> Either String Word32
wrapperFrame elf symbol = go (ELF.symbolValue symbol) 0
  where
    end = ELF.symbolValue symbol + ELF.symbolSize symbol
    go address reserved
      | address >= end = Left "stack bound: rb_menu_engine_entry never switches stacks"
      | otherwise = case indexedWords elf address of
          Nothing -> Left "stack bound: rb_menu_engine_entry leaves its section"
          Just word -> case W.classify W.Strict address word of
            W.Reserve bytes -> go (address + 4) (reserved + bytes)
            W.Neutral -> go (address + 4) reserved
            W.Jump cond _ | cond /= A32.Cond 14 -> go (address + 4) reserved
            W.Refuse W.UnaccountedSpWrite -> Right reserved
            _ -> Left "stack bound: rb_menu_engine_entry transfers control or releases stack before switching stacks"

