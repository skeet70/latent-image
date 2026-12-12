module LinkedReferences
  ( linkedReferences
  , referenceSet
  , SiteException (..)
  , allocatedAddress
  , ownExtent
  , resolvedTargets
  , Linked (..)
  , Dispatcher (..)
  , DispatcherKind (..)
  , Provenance (..)
  , Words (..)
  , Outcome (..)
  , Value (..)
  , Origin (..)
  , DispatchCall (..)
  , Dispatch (..)
  , dispatchAnalysis
  , describeValue
  , hex
  ) where

import qualified A32 as A
import qualified ArmElf as E
import Data.Bits ((.&.), (.|.), complement, shiftL, xor)
import Data.Int (Int32)
import Data.List (intercalate, isPrefixOf, nub, sort, sortOn, (\\))
import qualified Data.Map.Strict as M
import Data.Maybe (catMaybes, isJust)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)
import RegisterWalk (continuingWrites, walkStates)
import qualified StackWalk as W

-- | An owned function that transfers to the address it receives in `dispatcherRegister`, with the
-- rule each direct call to it must meet and, when declared, the argument words it passes its target.
-- A call inside another declared dispatcher that passes that dispatcher's own unmodified target
-- register forwards: what reaches it is judged at the forwarder's own calls.
data Dispatcher = Dispatcher {dispatcherSymbol :: String, dispatcherRegister :: Int, dispatcherKind :: DispatcherKind, dispatcherWords :: Maybe Words}
  deriving (Eq, Show)

-- | ConstantTarget: every call carries exact constants, stock targets the image reaches (the catalog
-- requires each to be declared). OwnedTarget: every call carries exact addresses inside this
-- image's code, or the word at an offset of in-image read-only tables its function receives in an
-- argument; stock cannot reach the function (it is no exported entry and no data reference takes
-- its address). KernelSlot: the target is a kernel slot's content; a call carrying exact constants is
-- judged like a constant-target call, any other is listed, not judged, and the content check is owed
-- where the text says. CallbackTarget: stock supplies the target;
-- every call carries it from a declared provenance.
data DispatcherKind = ConstantTarget | OwnedTarget | KernelSlot String | CallbackTarget [Provenance] deriving (Eq, Show)

-- | FieldOf caller register path: a word the caller loads through the offsets in turn from its entry
-- value of the register, with no store outside the stack and no call before the loads (the word
-- stock's structure held when the caller was entered). ParameterOf entry register: the entry value
-- of the register in the named exported entry. NullCallback: the constant 0, a call without a
-- callback, which the dispatcher does not enter. StockTable table levels: a word of the stock table
-- at that address, loaded at a run-time index through that many levels (a row address the table
-- holds, then a word of the row).
data Provenance = FieldOf String Int [Int32] | ParameterOf String Int | NullCallback | StockTable Word32 Int deriving (Eq, Show)

-- | The argument words a dispatcher passes its target: the count a register holds at each call
-- (WordsIn), or a fixed number (FixedWords). A forwarder's count is derived from its calls.
data Words = WordsIn Int | FixedWords Int deriving (Eq, Show)

-- | A dispatcher call or indirect transfer the walk cannot judge, declared at its site and bound to the
-- instruction word there, with a stated reading of where its target comes from. A site of an
-- owned-target dispatcher may name the in-image words its target is loaded from (`exceptionTable`):
-- each must lie in the image's read-only data and hold the start of one of its functions. A site of a
-- constant-target dispatcher, or an indirect transfer the walk leaves opaque, may name its target set
-- (`exceptionTargets`): the set holds every constant the walk sees at the site, each member is a verified
-- stock entry (the catalog judges that), and the members are then the site's targets. A target set may also
-- name its base sites (`exceptionBase`): in the image this one is a variant of, the sites of the same call whose
-- targets the gate does not judge. The dispatcher analysis does not read them.
data SiteException = SiteException {exceptionSite :: Word32, exceptionWord :: Word32, exceptionReading :: String, exceptionTable :: [Word32], exceptionTargets :: [Word32], exceptionBase :: [Word32]}
  deriving (Eq, Show)

-- | `Excepted reading targets`: a call its site exception takes, with the exception's target set (empty when it
-- declares none).
data Outcome = Resolved [Word32] | Forwarded | FromProvenance | KernelInternal | Excepted String [Word32] | Refused String deriving (Eq, Show)

-- | The targets a call resolves to: the exact constants it carries, or its site exception's target set.
resolvedTargets :: Outcome -> [Word32]
resolvedTargets outcome = case outcome of
  Resolved targets -> targets
  Excepted _ targets -> targets
  _ -> []

-- | A call to a declared dispatcher: its site, caller, dispatcher, outcome and the distinct values
-- its target register holds there on the paths the walk follows (Nothing: unknown).
-- The distinct r0-r3 the paths bring there are kept for the argument check, and for a resolved call
-- the argument words it passes (Nothing: untraced).
data DispatchCall = DispatchCall {callSite :: Word32, callCaller :: String, callDispatcher :: String, callOutcome :: Outcome, callValues :: [Maybe Value], callRegisters :: [[Maybe Value]], callWords :: Maybe [Int]}
  deriving (Eq, Show)

-- | Every call to a declared dispatcher with its outcome; the dispatchers the walk discovers (a
-- function with an indirect transfer through an unmodified entry register, or one passing an
-- unmodified entry register to a discovered dispatcher as its target, with that register); the
-- indirect transfers whose target is neither a constant nor an entry register (site, function and what the
-- walk holds for the target), outside this analysis unless a target set covers them; the declared dispatchers
-- whose argument word count is neither declared nor
-- derived; and the refusals: a refused call, a call the walk never reached, a declared dispatcher
-- the image does not define, a constant- or owned-target dispatcher stock can reach, a parameter
-- provenance naming no exported entry, a stock-table provenance inside the image, a declared table
-- word outside the image's read-only data or not one of its functions, a target set at a dispatcher call that
-- is not a constant-target dispatcher's or missing a constant the walk sees there, and any difference
-- between the discovered and declared sets.
data Dispatch = Dispatch {dispatchCalls :: [DispatchCall], dispatchDiscovered :: [(String, Int)], dispatchOpaque :: [(Word32, String, String)], dispatchUntraced :: [String], dispatchRefusals :: [String]}
  deriving (Eq, Show)

-- | A value in the walk: a constant with the instructions it was derived from; the function's entry
-- value of an argument (r0-r3, then the stack words: argument 4 is the word at entry sp); a word
-- loaded through a path of constant offsets from an argument's value while memory is unwritten
-- (Field), or at one offset after a store or call (Slot, admitted only for an in-image read-only
-- table); the entry sp plus an offset (Frame); or a word of the table at a constant address loaded at
-- a run-time index through some levels (Indexed). `Unwritten`, held under `memory`, marks that no
-- store outside the stack and no call has happened since entry; held under `confined`, that no
-- address of the stack has escaped to memory or to a callee.
data Value = Known Word32 [Origin] | Entry Int | Field Int [Int32] | Slot Int Int32 | Frame Int32 | Indexed Word32 Int | Unwritten deriving (Eq, Show)

-- | Where a constant comes from: a literal-pool word, an immediate (MOV, MVN, MOVW, MOVT), or an
-- operation the walk models completely (ADD, SUB, AND, ORR, EOR, BIC of an immediate or of a register
-- holding a constant, MOV of a register) on constants. A value is exact when it comes from exact
-- operands through a modelled operation; it is unknown when an operand is unknown or the operation
-- is not modelled. Paths bringing different exact values to a site make an exact set, each member
-- judged as a target; a path bringing an unknown makes the site unknown. A word stored to the stack
-- and loaded back keeps its value while no stack address has escaped.
data Origin = Literal Word32 | Immediate Word32 | Arithmetic Word32 deriving (Eq, Ord, Show)

-- | A branch to a function start carries r0-r3 and the first four stack words there. `Opaque` carries what the walk
-- holds for the target; `Covered` marks an indirect transfer a target set covers, with the constant the walk saw.
data Found = Target Word32 | Branch Word32 Word32 [Maybe Value] | Indirect Value | Opaque Word32 String | Covered Word32 (Maybe Word32) deriving (Eq, Show)

memory, confined :: A.Reg
memory = A.Reg 16
confined = A.Reg 17

-- | The stack word at an offset from entry sp, held as a pseudo-register.
slot :: Int32 -> A.Reg
slot offset = A.Reg (slotBase + fromIntegral offset)

slotBase :: Int
slotBase = 0x1000000

isSlot :: A.Reg -> Bool
isSlot (A.Reg n) = n >= slotBase `div` 2

-- | An image's references: every target (relocations, direct branches, walked transfers and the targets calls to
-- declared dispatchers resolve to); the transfer targets among them (branch relocations, direct branches, walked
-- transfers and dispatcher targets); the constant-target dispatchers' targets; and the dispatcher analysis.
data Linked = Linked {linkedTargets :: S.Set Word32, linkedTransfers :: S.Set Word32, linkedConstantTargets :: S.Set Word32, linkedDispatch :: Dispatch}
  deriving (Eq, Show)

-- | The image's references, refused when the dispatcher analysis refuses.
linkedReferences :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String Linked
linkedReferences dispatchers exceptions elf = do
  (references, transfers, dispatch) <- analyse dispatchers exceptions elf
  let constants = resolved dispatchers dispatch (const True)
  case dispatchRefusals dispatch of
    [] -> pure (Linked (S.union references constants) (S.union transfers constants) (resolved dispatchers dispatch (== ConstantTarget)) dispatch)
    refusals -> Left ("dispatcher analysis: " ++ unwords refusals)

-- | The reference targets with every target a call to a declared dispatcher resolves to, whether or not
-- the analysis refuses.
referenceSet :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String (S.Set Word32)
referenceSet dispatchers exceptions elf = do
  (references, _, dispatch) <- analyse dispatchers exceptions elf
  pure (S.union references (resolved dispatchers dispatch (const True)))

resolved :: [Dispatcher] -> Dispatch -> (DispatcherKind -> Bool) -> S.Set Word32
resolved dispatchers dispatch kinds = S.fromList (concat [resolvedTargets (callOutcome call) | call <- dispatchCalls dispatch, any (\d -> dispatcherSymbol d == callDispatcher call && kinds (dispatcherKind d)) dispatchers])

dispatchAnalysis :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String Dispatch
dispatchAnalysis dispatchers exceptions elf = (\(_,_,dispatch) -> dispatch) <$> analyse dispatchers exceptions elf

describeValue :: Maybe Value -> String
describeValue held = case held of
  Nothing -> "unknown"
  Just (Known constant origins) -> hex constant ++ "(" ++ intercalate "," (map origin origins) ++ ")"
  Just (Entry register) -> "entry-" ++ argument register
  Just (Field register path) -> "field-" ++ argument register ++ concatMap (\offset -> "[" ++ show offset ++ "]") path
  Just (Slot register offset) -> "slot-" ++ argument register ++ "[" ++ show offset ++ "]"
  Just (Frame offset) -> "frame" ++ show offset
  Just (Indexed table levels) -> "indexed-" ++ hex table ++ "/" ++ show levels
  Just Unwritten -> "unwritten"
  where
    argument register = if register < 4 then 'r' : show register else "stack" ++ show (register - 4)
    origin (Literal address) = "literal@" ++ hex address
    origin (Immediate address) = "immediate@" ++ hex address
    origin (Arithmetic address) = "arithmetic@" ++ hex address

hex :: Word32 -> String
hex address = "0x" ++ let digits = showHex address "" in replicate (8 - length digits) '0' ++ digits

analyse :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String (S.Set Word32, S.Set Word32, Dispatch)
analyse dispatchers exceptions elf = do
  relocations <- E.addressRelocations elf
  let taken = S.fromList [E.addressTarget relocation | relocation <- relocations, E.addressKind relocation == E.DataReference]
      transfers = S.unions (S.fromList [E.addressTarget relocation | relocation <- relocations, E.addressKind relocation /= E.DataReference] : direct : [S.fromList [target | Target target <- results] | (_, results) <- walked])
  pure (S.unions [S.fromList (map E.addressTarget relocations),transfers], transfers, dispatch taken)
  where
    globalNames = S.fromList (map E.symbolName (E.globalSymbols elf))
    -- An exported entry: a global defined symbol that is no Rust item.
    exportedNames = S.fromList [E.symbolName symbol | symbol <- E.globalSymbols elf, E.symbolSection symbol `notElem` [E.Undefined,E.Absolute], not (any (`isPrefixOf` E.symbolName symbol) ["_R","_ZN"])]
    functionSymbols = M.fromList [((E.symbolValue symbol,E.symbolSize symbol),E.symbolName symbol) | symbol <- reverse (E.elfSymbols elf), E.symbolKind symbol == E.FunctionSymbol || E.symbolKind symbol == E.OtherSymbol && S.member (E.symbolName symbol) globalNames, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
    functionAt = M.fromList [(start,name) | ((start,_),name) <- M.toList functionSymbols]
    startOf = M.fromList [(name,start) | ((start,_),name) <- M.toList functionSymbols]
    functions = M.keys functionSymbols
    walked = [(function,walk function) | function <- functions]
    sections = zip [0 :: Int ..] (E.elfSections elf)
    -- A data object linked into an executable section (a Rust static placed in .menu_engine) is data, whatever its
    -- words would decode to: its words are neither instructions nor branch sites.
    code = M.fromList
      [ (address,word)
      | (index,section) <- sections, E.sectionExecutable section, E.sectionAllocated section, E.sectionSize section >= 4
      , let start = E.sectionAddress section
      , address <- [start,start+4 .. start+E.sectionSize section-4]
      , isCode index address, not (inObject index address), Just word <- [E.wordAt elf address]
      ]
    mappings = M.fromList
      [(index,sortOn fst [(E.symbolValue symbol,"$a" `isPrefixOf` E.symbolName symbol) | symbol <- E.elfSymbols elf, E.symbolSection symbol == E.InSection index, any (`isPrefixOf` E.symbolName symbol) ["$a","$d","$t"]]) | (index,_) <- sections]
    isCode index address = case takeWhile ((<= address) . fst) (M.findWithDefault [] index mappings) of
      [] -> True
      markers -> snd (last markers)
    objects = M.fromListWith (++)
      [ (index,[(E.symbolValue symbol,toInteger (E.symbolValue symbol) + toInteger (E.symbolSize symbol))])
      | symbol <- E.elfSymbols elf, E.symbolKind symbol == E.ObjectSymbol, E.symbolSize symbol > 0
      , E.InSection index <- [E.symbolSection symbol] ]
    inObject index address = any (\(low,high) -> low <= address && toInteger address < high) (M.findWithDefault [] index objects)
    direct = S.fromList [target | (address,word) <- M.toList code, Just target <- [E.directBranchTarget address word]]
    -- A word of the image's read-only data: allocated, neither writable nor executable.
    readOnly address = any (\section -> E.sectionAllocated section && not (E.sectionWritable section) && not (E.sectionExecutable section)
      && E.sectionAddress section <= address && toInteger address + 4 <= toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)) (E.elfSections elf)
    -- An in-image table word holding the start of one of the image's functions.
    tableEntry address = if readOnly address then E.wordAt elf address >>= \word -> if M.member word functionAt then Just word else Nothing else Nothing
    -- Each function starts with r0-r3 and its stack arguments holding their entry values, sp at its entry
    -- value, memory unwritten and no stack address escaped.
    initial = M.fromList ((memory,Unwritten) : (confined,Unwritten) : (A.sp,Frame 0) : [(A.Reg n,Entry n) | n <- [0 .. 3]] ++ [(slot (4 * fromIntegral n),Entry (4 + n)) | n <- [0 .. 7 :: Int]])
    walk (start,size) = walkStates meet initial step [start]
      where
        inside address = start <= address && toInteger address < toInteger start + toInteger size && M.member address code
        step address registers = case M.lookup address code of
          Just word | inside address ->
            let instruction = A.decode address word
                (taken,after) = transfer address word instruction registers
             in (filter (inside . fst) (successors address word instruction registers taken after), found address instruction registers taken)
          _ -> ([],[])
    -- A register keeps its value where both states agree; a constant keeps the origins of both.
    meet left right = M.mapMaybe id (M.intersectionWith agree left right)
    agree (Known constant origins) (Known other others) | constant == other = Just (Known constant (S.toList (S.fromList (origins ++ others))))
    agree held other = if held == other then Just held else Nothing
    known registers register = case M.lookup register registers of
      Just (Known constant _) -> Just constant
      _ -> Nothing
    value address registers register
      | register == A.pc = Just (address+8)
      | otherwise = known registers register
    frame (Just (Frame _)) = True
    frame _ = False
    dropSlots = M.filterWithKey (\register _ -> not (isSlot register))
    -- A load through an argument or a field path extends the path while memory is unwritten; after a store or a
    -- call, a load at an offset from an argument's value is that argument's table word.
    through registers base offset = case (M.lookup memory registers,M.lookup base registers) of
      (Just Unwritten,Just (Entry register)) -> Just (Field register [offset])
      (Just Unwritten,Just (Field register path)) -> Just (Field register (path ++ [offset]))
      (_,Just (Entry register)) -> Just (Slot register offset)
      _ -> Nothing
    -- A word loaded at a run-time index from a constant table, or from a row such a load gave; a shifted index
    -- register is never the table.
    indexed base index unshifted = case (base,index) of
      (Just (Indexed table levels),other) | not (frame other) -> Just (Indexed table (levels + 1))
      (other,Just (Indexed table levels)) | unshifted, not (frame other) -> Just (Indexed table (levels + 1))
      (Just (Known table _),other) | not (frame other) -> Just (Indexed table 1)
      (other,Just (Known table _)) | unshifted, not (frame other) -> Just (Indexed table 1)
      _ -> Nothing
    transfer address word instruction before = case instruction of
      A.MoveWide condition destination immediate -> assign condition destination (Just (Known immediate [Immediate address]))
      A.MoveTop condition destination immediate -> assign condition destination (case M.lookup destination before of
        Just (Known low origins) -> Just (Known ((low .&. 0xffff) .|. (immediate `shiftL` 16)) (origins ++ [Immediate address]))
        _ -> Nothing)
      A.DataProcessing condition operation _ destination source operand
        | operation `elem` [A.CMP,A.CMN,A.TST,A.TEQ] -> (before,before)
        | operation == A.MOV, A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.pc -> assign condition destination (M.lookup register before)
        | operation `elem` [A.ADD,A.SUB], Just (Frame offset) <- M.lookup source before, Just amount <- operandValue address before operand ->
            assign condition destination (Just (Frame (if operation == A.ADD then offset + fromIntegral amount else offset - fromIntegral amount)))
        | otherwise -> escape ([source | operation `notElem` [A.MOV,A.MVN]] ++ operandRegisters operand)
            (assign condition destination ((\constant -> Known constant [origin operation operand]) <$> calculate operation (value address before source) (operandValue address before operand)))
      A.Load condition A.Word False destination base (A.OffsetImmediate offset) indexing
        | base == A.pc, indexing == A.OffsetOnly -> let pool = address+8+fromIntegral offset in assign condition destination ((\loaded -> Known loaded [Literal pool]) <$> E.wordAt elf pool)
        | destination /= A.pc, destination /= base, Just (Frame at) <- M.lookup base before ->
            let (stored,moved) = framed at offset indexing base
             in change condition (moved . set destination (M.lookup (slot stored) before))
        | indexing == A.OffsetOnly, Just held <- through before base offset -> assign condition destination (Just held)
        | indexing == A.OffsetOnly, Just (Indexed table levels) <- M.lookup base before -> assign condition destination (Just (Indexed table (levels + 1)))
      A.Load condition A.Word False destination base (A.OffsetRegister True index shift amount) A.OffsetOnly
        | destination /= A.pc, Just held <- indexed (M.lookup base before) (M.lookup index before) (shift == A.LSL && amount == 0) -> assign condition destination (Just held)
      A.Load condition A.Dual False destination@(A.Reg first) base (A.OffsetImmediate offset) indexing
        | destination /= base, A.Reg (first + 1) /= base, Just (Frame at) <- M.lookup base before ->
            let (stored,moved) = framed at offset indexing base
             in change condition (moved . set destination (M.lookup (slot stored) before) . set (A.Reg (first + 1)) (M.lookup (slot (stored + 4)) before))
      A.LoadMultiple condition base A.IncrementAfter False registers
        | Just _ <- through before base 0, A.pc `notElem` registers, base `notElem` registers ->
            let after = foldr (\(index,loaded) -> maybe id (M.insert loaded) (through before base (4 * index))) (foldr M.delete before (W.writes address word)) (zip [0 ..] registers)
             in (after,if condition == A.Cond 14 then after else meet before after)
      A.LoadMultiple condition base mode writeback registers
        | A.pc `notElem` registers, base `notElem` registers, Just (Frame at) <- M.lookup base before ->
            let first = blockStart mode at (length registers)
                moved = if writeback then M.insert base (Frame (blockEnd mode at (length registers))) else id
             in change condition (moved . foldr (.) id [set register (M.lookup (slot (first + 4 * index)) before) | (index,register) <- zip [0 ..] (sort registers)])
      A.Store condition width source base offset indexing -> case (M.lookup base before,offset) of
        (Just (Frame at),A.OffsetImmediate amount) | base /= source ->
          let (stored,moved) = framed at amount indexing base
              written = case (width,source) of
                (A.Word,_) -> set (slot stored) (M.lookup source before)
                (A.Dual,A.Reg first) -> set (slot stored) (M.lookup source before) . set (slot (stored + 4)) (M.lookup (A.Reg (first + 1)) before)
                _ -> M.delete (slot (stored - stored `mod` 4))
           in escape (source : [A.Reg (n + 1) | width == A.Dual, A.Reg n <- [source]]) (change condition (moved . written))
        (Just (Frame _),_) -> escape [source] (let after = dropSlots (foldr M.delete before (writes address word instruction)) in (after,after))
        _ -> escape [source] (unframed base)
      A.StoreMultiple condition base mode writeback registers
        | Just (Frame at) <- M.lookup base before, base `notElem` registers ->
            let first = blockStart mode at (length registers)
                moved = if writeback then M.insert base (Frame (blockEnd mode at (length registers))) else id
             in escape registers (change condition (moved . foldr (.) id [set (slot (first + 4 * index)) (M.lookup register before) | (index,register) <- zip [0 ..] (sort registers)]))
        | otherwise -> escape registers (unframed base)
      A.Branch _ True _ -> called
      A.BranchExchange _ True _ -> called
      A.Rejected reason | Just written <- continuingWrites word reason -> let after = dropSlots (foldr M.delete before (memory : written ++ W.writes address word)) in (after,after)
      _ -> let after = foldr M.delete before (writes address word instruction) in (after,after)
      where
        origin operation operand = case operand of
          A.Immediate _ | operation `elem` [A.MOV,A.MVN] -> Immediate address
          _ -> Arithmetic address
        assign condition destination result = change condition (set destination result)
        change condition update = let after = update before in (after,if condition == A.Cond 14 then after else meet before after)
        set register = maybe (M.delete register) (M.insert register)
        -- The stack word an immediate-offset transfer through a Frame base reaches, and its base writeback.
        framed at amount indexing base =
          ( if indexing == A.PostIndexed then at else at + amount
          , if indexing == A.OffsetOnly then id else M.insert base (Frame (at + amount)) )
        -- A register holding a stack address that is used for anything but a modelled frame offset, stored, or
        -- passed to a callee lets the stack escape: from then on any unknown store or call may write it.
        escape registers (taken,after)
          | any (frame . flip M.lookup before) registers = (M.delete confined taken,M.delete confined after)
          | otherwise = (taken,after)
        -- A store through a base that is no known stack address may reach the stack when the base is sp or the
        -- stack has escaped.
        unframed base = let after = (if base == A.sp || M.notMember confined before then dropSlots else id) (foldr M.delete before (writes address word instruction)) in (after,after)
        -- A callee may write the stack only through an address it was given or that escaped before.
        called =
          let given = any (frame . flip M.lookup before . A.Reg) [0 .. 3]
              after = foldr M.delete before (writes address word instruction)
              settled = if given || M.notMember confined before then dropSlots (M.delete confined after) else after
           in (settled,settled)
    blockStart mode at count = case mode of
      A.IncrementAfter -> at
      A.IncrementBefore -> at + 4
      A.DecrementAfter -> at - 4 * fromIntegral count + 4
      A.DecrementBefore -> at - 4 * fromIntegral count
    blockEnd mode at count = case mode of
      A.IncrementAfter -> at + 4 * fromIntegral count
      A.IncrementBefore -> at + 4 * fromIntegral count
      _ -> at - 4 * fromIntegral count
    -- Registers an instruction writes; memory counts as written by a store outside the stack and by a call.
    writes address word instruction = W.writes address word ++ case instruction of
      A.Load _ _ _ _ base _ indexing | indexing /= A.OffsetOnly -> [base]
      A.Store _ _ _ base _ indexing -> [base | indexing /= A.OffsetOnly] ++ [memory | base /= A.sp]
      A.LoadMultiple _ base _ True _ -> [base]
      A.StoreMultiple _ base _ writeback _ -> [base | writeback] ++ [memory | base /= A.sp]
      A.Branch _ True _ -> [memory]
      A.BranchExchange _ True _ -> [memory]
      _ -> []
    operandValue address registers operand = case operand of
      A.Immediate immediate -> Just immediate
      A.ShiftedImmediate register A.LSL 0 -> value address registers register
      _ -> Nothing
    operandRegisters operand = case operand of
      A.Immediate _ -> []
      A.ShiftedImmediate register _ _ -> [register]
      A.ShiftedRegister register _ amount -> [register,amount]
    calculate operation left right = case operation of
      A.MOV -> right
      A.MVN -> complement <$> right
      A.ADD -> (+) <$> left <*> right
      A.SUB -> (-) <$> left <*> right
      A.ORR -> (.|.) <$> left <*> right
      A.AND -> (.&.) <$> left <*> right
      A.BIC -> (\a b -> a .&. complement b) <$> left <*> right
      A.EOR -> xor <$> left <*> right
      _ -> Nothing
    successors address word instruction before taken after = case instruction of
      A.Branch condition False target -> (target,before) : fallthrough condition
      A.Branch _ True _ -> [(address+4,after)]
      A.BranchExchange _ True _ -> [(address+4,after)]
      A.BranchExchange condition False register -> [(target,before) | Just target <- [value address before register]] ++ fallthrough condition
      A.Load condition _ _ destination _ _ _ | destination == A.pc -> [(target,taken) | Just target <- [known taken A.pc]] ++ fallthrough condition
      A.LoadMultiple condition _ _ _ registers | A.pc `elem` registers -> fallthrough condition
      A.DataProcessing condition _ _ destination _ _ | destination == A.pc -> [(target,taken) | Just target <- [known taken A.pc]] ++ fallthrough condition
      A.Rejected reason | isJust (continuingWrites word reason) -> [(address+4,after)]
      A.Rejected _ -> []
      _ -> [(address+4,after)]
      where
        fallthrough condition = if condition == A.Cond 14 then [] else [(address+4,before)]
    -- What a visit finds: transfer targets; each direct branch to a function start with r0-r3 and the first four
    -- stack words there (so calls are matched to dispatchers and forwarders discovered afterwards); indirect
    -- transfers through a register holding an entry r0-r3 value; and other indirect transfers to an unknown target,
    -- whose declared target set, where the site holds its word, gives their targets.
    found address instruction before after = case instruction of
      A.Branch _ _ target -> Target target : [Branch address target (arguments before) | M.member target functionAt]
      A.BranchExchange _ _ register
        | register == A.lr -> maybe [] (pure . Target) (value address before register)
        | otherwise -> covered (maybe (indirect register (M.lookup register before)) (pure . Target) (value address before register))
      A.Load _ _ _ destination base _ _ | destination == A.pc -> covered (maybe [Opaque address "load" | base /= A.sp] (pure . Target) (known after A.pc))
      A.DataProcessing _ _ _ destination _ operand | destination == A.pc -> covered $ case known after A.pc of
        Just target -> [Target target]
        Nothing | A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.lr -> indirect register (M.lookup register before)
        Nothing -> [Opaque address "computed"]
      _ -> []
      where
        indirect _ (Just held@(Entry register)) | register < 4 = [Indirect held]
        indirect (A.Reg number) held = [Opaque address ('r' : show number ++ "=" ++ describeValue held)]
        covered results = case M.lookup address transferSets of
          Nothing -> results
          Just members -> map Target members ++ concatMap (\result -> case result of
            Opaque _ _ -> [Covered address Nothing]
            Target target -> [Target target,Covered address (Just target)]
            other -> [other]) results
    -- The target sets declared at indirect transfers, where the site still holds its word.
    transferSets = M.fromList [(exceptionSite exception,exceptionTargets exception) | exception <- exceptions, not (null (exceptionTargets exception)), M.lookup (exceptionSite exception) code == Just (exceptionWord exception)]
    coveredSites = [(site,seen) | (_,results) <- walked, Covered site seen <- results]
    arguments registers = [M.lookup (A.Reg n) registers | n <- [0 .. 3]] ++ case M.lookup A.sp registers of
      Just (Frame at) -> [M.lookup (slot (at + 4 * n)) registers | n <- [0 .. 3]]
      _ -> replicate 4 Nothing
    addresses = M.fromList [(E.symbolName symbol,E.symbolValue symbol) | symbol <- E.elfSymbols elf, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
    declared = [(dispatcher,address) | dispatcher <- dispatchers, Just address <- [M.lookup (dispatcherSymbol dispatcher) addresses]]
    byAddress = M.fromList [(address,dispatcher) | (dispatcher,address) <- declared]
    -- A function's declared dispatcher, when it is one.
    ownDeclaration name = lookup name [(dispatcherSymbol dispatcher,dispatcher) | (dispatcher,_) <- declared]
    branches = [(functionSymbols M.! function,site,target,values) | (function,results) <- walked, Branch site target values <- results]
    callsAt = M.fromListWith (++) [((site,target,caller),[values]) | (caller,site,target,values) <- branches, M.member target byAddress]
    judged taken = [DispatchCall site caller (dispatcherSymbol dispatcher) (except site (judge taken caller dispatcher helds)) (nub helds) (nub (map (take 4) registers)) Nothing | ((site,target,caller),registers) <- M.toList callsAt, Just dispatcher <- [M.lookup target byAddress], let helds = map (!! dispatcherRegister dispatcher) registers]
    -- A declared site exception takes a call the rules refuse while the site still holds its word.
    exceptionAt = M.fromList [(exceptionSite exception,exception) | exception <- exceptions]
    except site outcome = case (outcome,M.lookup site exceptionAt) of
      (Refused _,Just exception) | M.lookup site code == Just (exceptionWord exception) -> Excepted (exceptionReading exception) (exceptionTargets exception)
      _ -> outcome
    judge taken caller dispatcher helds = case dispatcherKind dispatcher of
      _ | all (forwarded caller) helds -> Forwarded
      ConstantTarget | Just constants <- exactSet helds -> Resolved constants
      OwnedTarget
        | Just constants <- exactSet helds, all inCode constants -> Resolved constants
        | Just constants <- exactSet helds -> Refused ("outside-image-code:" ++ unwords (map hex (filter (not . inCode) constants)))
        | Just argumentTable <- tableArgument helds -> either Refused Resolved (tableTargets taken caller argumentTable)
      KernelSlot _ | Just constants <- exactSet helds -> Resolved constants
      KernelSlot _ -> KernelInternal
      CallbackTarget provenances | all (fromProvenance caller provenances) helds -> FromProvenance
      _ -> Refused (unwords (map describeValue (nub helds)))
    -- The exact values the paths bring to the site, when every path brings one.
    exactSet helds = if all known' helds then Just (sort (nub [constant | Just (Known constant _) <- helds])) else Nothing
    known' (Just (Known _ _)) = True
    known' _ = False
    inCode address = M.member address code
    -- Every path loads the target at one offset of what one argument of the calling function points to.
    tableArgument helds = case nub (map tableWord helds) of
      [Just argumentTable] -> Just argumentTable
      _ -> Nothing
    tableWord held = case held of
      Just (Field register [offset]) | register < 8 -> Just (register,offset)
      Just (Slot register offset) | register < 8 -> Just (register,offset)
      _ -> Nothing
    -- The tables an owned function is given: it is no exported entry and no data reference takes its address,
    -- every direct branch to it is walked and passes exact addresses in the argument, and the word at the offset
    -- of each is an in-image read-only word holding the start of one of the image's functions.
    tableTargets taken caller (argument,offset) = do
      start <- maybe (Left ("table-caller-unknown:" ++ caller)) Right (M.lookup caller startOf)
      if S.member caller exportedNames || S.member start taken then Left ("table-caller-reachable:" ++ hex start) else Right ()
      let calls = [values | (_,_,target,values) <- branches, target == start]
          walkedSites = S.fromList [site | (_,site,target,_) <- branches, target == start]
          unwalked = [site | (site,word) <- M.toList code, E.directBranchTarget site word == Just start, not (S.member site walkedSites)]
      if null unwalked && not (null calls) then Right () else Left ("table-call-unwalked:" ++ unwords (map hex unwalked))
      tables <- maybe (Left ("table-unknown:" ++ unwords (map (describeValue . (!! argument)) calls))) Right (exactSet (map (!! argument) calls))
      let slots = [table + fromIntegral offset | table <- tables]
          targets = map tableEntry slots
      if all isJust targets then Right (sort (nub (catMaybes targets))) else Left ("table-outside-image:" ++ unwords [hex address | (address,Nothing) <- zip slots targets])
    forwarded caller held = case (ownDeclaration caller,held) of
      (Just own,Just (Entry register)) -> register == dispatcherRegister own
      _ -> False
    fromProvenance caller provenances held = case held of
      Just (Field register path) -> FieldOf caller register path `elem` provenances
      Just (Entry register) -> ParameterOf caller register `elem` provenances
      Just (Known 0 _) -> NullCallback `elem` provenances
      Just (Indexed table levels) -> StockTable table levels `elem` provenances
      _ -> False
    -- The argument word counts: declared, then to a fixed point a forwarder's, when every forwarded call it makes
    -- passes one count: its own entry register where its callee counts in a register, the exact constant there,
    -- or its callee's fixed count.
    counts calls = settle (M.fromList [(dispatcherSymbol dispatcher,count) | (dispatcher,_) <- declared, Just count <- [dispatcherWords dispatcher]])
      where
        forwarding = M.fromListWith (++) [(callCaller call,[call]) | call <- calls, callOutcome call == Forwarded]
        settle settled =
          let new = M.fromList [(caller,count) | (caller,mine) <- M.toList forwarding, M.notMember caller settled, let passes = map (passed settled) mine, all isJust passes, [count] <- [nub (catMaybes passes)]]
           in if M.null new then settled else settle (M.union settled new)
        passed settled call = case M.lookup (callDispatcher call) settled of
          Just (FixedWords count) -> Just (FixedWords count)
          Just (WordsIn register) -> case nub (map (!! register) (callRegisters call)) of
            [Just (Entry entry)] | entry < 4 -> Just (WordsIn entry)
            helds | Just [count] <- exactSet helds -> Just (FixedWords (fromIntegral count))
            _ -> Nothing
          Nothing -> Nothing
    traced calls =
      let wordCounts = counts calls
          wordsOf call = case (resolvedTargets (callOutcome call),M.lookup (callDispatcher call) wordCounts) of
            (_ : _,Just (FixedWords count)) -> Just [count]
            (_ : _,Just (WordsIn register)) -> map fromIntegral <$> exactSet (map (!! register) (callRegisters call))
            _ -> Nothing
       in ([call {callWords = wordsOf call} | call <- calls],sort [dispatcherSymbol dispatcher | (dispatcher,_) <- declared, M.notMember (dispatcherSymbol dispatcher) wordCounts])
    -- Every direct branch to a declared dispatcher must have been reached by the walk.
    staticSites = [address | (address,word) <- M.toList code, Just target <- [E.directBranchTarget address word], M.member target byAddress]
    -- A function transferring through an unmodified entry register, then, to a fixed point, any
    -- function passing an unmodified entry register as a discovered dispatcher's target.
    discovered = S.toList (grow (S.fromList [(functionSymbols M.! function,register) | (function,results) <- walked, Indirect (Entry register) <- results]))
    grow found' =
      let byName = M.fromListWith (++) [(name,[register]) | (name,register) <- S.toList found']
          more = S.fromList [(caller,register) | (caller,_,target,values) <- branches, Just name <- [M.lookup target functionAt], targetRegister <- M.findWithDefault [] name byName, Just (Entry register) <- [values !! targetRegister], register < 4]
          next = S.union found' more
       in if next == found' then found' else grow next
    declaredSet = sort [(dispatcherSymbol dispatcher,dispatcherRegister dispatcher) | dispatcher <- dispatchers]
    opaque = sort (nub [(site,functionSymbols M.! function,held) | (function,results) <- walked, Opaque site held <- results])
    dispatch taken = let (calls,untraced) = traced (judged taken) in Dispatch calls discovered opaque untraced (refusals calls taken)
    refusals calls taken
      | null dispatchers && null exceptions = []
      | otherwise =
          ["refused-call:" ++ hex (callSite call) ++ ":" ++ callCaller call ++ "->" ++ callDispatcher call ++ ":" ++ why | call <- calls, Refused why <- [callOutcome call]]
          ++ ["unused-site-exception:" ++ hex (exceptionSite exception) | exception <- exceptions, exceptionSite exception `notElem` ([callSite call | call <- calls, Excepted _ _ <- [callOutcome call]] ++ map fst coveredSites)]
          ++ ["table-site-not-owned-target:" ++ hex (exceptionSite exception) | exception <- exceptions, not (null (exceptionTable exception)), any (\call -> callSite call == exceptionSite exception && kindOf call /= Just OwnedTarget) calls]
          ++ ["target-set-not-constant-target:" ++ hex (exceptionSite exception) | exception <- exceptions, not (null (exceptionTargets exception)), any (\call -> callSite call == exceptionSite exception && kindOf call /= Just ConstantTarget) calls]
          ++ ["target-set-missing:" ++ hex (exceptionSite exception) ++ ":" ++ unwords (map hex missing) | exception <- exceptions, not (null (exceptionTargets exception))
             , let missing = sort (nub ([constant | call <- calls, callSite call == exceptionSite exception, Just (Known constant _) <- callValues call] ++ [constant | (site,Just constant) <- coveredSites, site == exceptionSite exception]) \\ exceptionTargets exception), not (null missing)]
          ++ ["table-outside-image:" ++ hex address | exception <- exceptions, address <- exceptionTable exception, not (isJust (tableEntry address))]
          ++ ["unreached-call:" ++ hex site | site <- staticSites, site `notElem` map callSite calls]
          ++ ["undefined-dispatcher:" ++ dispatcherSymbol dispatcher | dispatcher <- dispatchers, not (M.member (dispatcherSymbol dispatcher) addresses)]
          ++ ["reachable-dispatcher:" ++ dispatcherSymbol dispatcher | (dispatcher,address) <- declared, closedKind (dispatcherKind dispatcher), S.member (dispatcherSymbol dispatcher) exportedNames || S.member address taken]
          ++ ["unexported-provenance-entry:" ++ entry | dispatcher <- dispatchers, CallbackTarget provenances <- [dispatcherKind dispatcher], ParameterOf entry _ <- provenances, not (S.member entry exportedNames)]
          ++ ["image-table-provenance:" ++ hex table | dispatcher <- dispatchers, CallbackTarget provenances <- [dispatcherKind dispatcher], StockTable table _ <- provenances, allocatedAddress elf table]
          ++ ["undeclared-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- discovered, (name,register) `notElem` declaredSet]
          ++ ["undiscovered-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- declaredSet, (name,register) `notElem` discovered]
    kindOf call = dispatcherKind <$> lookup (callDispatcher call) [(dispatcherSymbol d,d) | d <- dispatchers]
    -- Constant- and owned-target dispatchers are judged at every call, so no call may escape the walk:
    -- stock cannot enter them and owned code cannot call them through a taken address.
    closedKind ConstantTarget = True
    closedKind OwnedTarget = True
    closedKind _ = False

allocatedAddress :: E.Elf -> Word32 -> Bool
allocatedAddress elf address = any contains (E.elfSections elf)
  where contains section = E.sectionAllocated section && E.sectionAddress section <= address && toInteger address < toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)

-- | The image's own extent: its allocated sections, the bytes it supplies, and a section's end where the image defines a
-- label there (its own end label is not stock for it). A gap between two sections is stock even where a load segment
-- spans it, and so is an unlabelled address after a section.
ownExtent :: E.Elf -> Word32 -> Bool
ownExtent elf address = allocatedAddress elf address || any ending (E.elfSections elf) && labelled
  where
    ending section = E.sectionAllocated section && toInteger (E.sectionAddress section) + toInteger (E.sectionSize section) == toInteger address
    labelled = any (\symbol -> E.symbolValue symbol == address && E.symbolSection symbol `notElem` [E.Undefined,E.Absolute]) (E.elfSymbols elf)
