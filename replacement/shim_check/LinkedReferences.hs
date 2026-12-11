module LinkedReferences
  ( linkedReferences
  , referenceSet
  , SiteException (..)
  , allocatedAddress
  , Dispatcher (..)
  , DispatcherKind (..)
  , Provenance (..)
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
import Data.List (intercalate, isPrefixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (isJust)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (showHex)
import RegisterWalk (continuingWrites, walkStates)
import qualified StackWalk as W

-- | An owned function that transfers to the address it receives in `dispatcherRegister`, with the
-- rule each direct call to it must meet. A call inside another declared dispatcher that passes that
-- dispatcher's own unmodified target register forwards: what reaches it is judged at the
-- forwarder's own calls.
data Dispatcher = Dispatcher {dispatcherSymbol :: String, dispatcherRegister :: Int, dispatcherKind :: DispatcherKind}
  deriving (Eq, Show)

-- | ConstantTarget: every call carries exact constants, stock targets the image reaches (the catalog
-- requires each to be declared). OwnedTarget: every call carries exact addresses inside this
-- image's code; stock cannot reach the function (it is no exported
-- entry and no data reference takes its address). KernelSlot: the target is a kernel slot's
-- content; calls are listed, not judged, and the content check is owed where the text says.
-- CallbackTarget: stock supplies the target; every call carries it from a declared provenance.
data DispatcherKind = ConstantTarget | OwnedTarget | KernelSlot String | CallbackTarget [Provenance] deriving (Eq, Show)

-- | FieldOf caller register path: a word the caller loads through the offsets in turn from its entry
-- value of the register, with no store outside the stack and no call before the loads (the word
-- stock's structure held when the caller was entered). ParameterOf entry register: the entry value
-- of the register in the named exported entry. NullCallback: the constant 0, a call without a
-- callback, which the dispatcher does not enter.
data Provenance = FieldOf String Int [Int32] | ParameterOf String Int | NullCallback deriving (Eq, Show)

-- | A dispatcher call the walk cannot judge, declared at its site and bound to the call's
-- instruction word, with a stated reading of where its target comes from.
data SiteException = SiteException {exceptionSite :: Word32, exceptionWord :: Word32, exceptionReading :: String}
  deriving (Eq, Show)

data Outcome = Resolved [Word32] | Forwarded | FromProvenance | KernelInternal | Excepted String | Refused String deriving (Eq, Show)

-- | A call to a declared dispatcher: its site, caller, dispatcher, outcome and the distinct values
-- its target register holds there on the paths the walk follows (Nothing: unknown).
-- The distinct r0-r3 the paths bring there are kept for the argument check.
data DispatchCall = DispatchCall {callSite :: Word32, callCaller :: String, callDispatcher :: String, callOutcome :: Outcome, callValues :: [Maybe Value], callRegisters :: [[Maybe Value]]}
  deriving (Eq, Show)

-- | Every call to a declared dispatcher with its outcome; the dispatchers the walk discovers (a
-- function with an indirect transfer through an unmodified entry register, or one passing an
-- unmodified entry register to a discovered dispatcher as its target, with that register); the
-- indirect transfers whose target is neither a constant nor an entry register (site and function),
-- outside this analysis; and the refusals: a refused call, a call the walk never reached, a declared
-- dispatcher the image does not define, a constant- or owned-target dispatcher stock can reach, a
-- parameter provenance naming no exported entry, and any difference between the discovered and
-- declared sets.
data Dispatch = Dispatch {dispatchCalls :: [DispatchCall], dispatchDiscovered :: [(String, Int)], dispatchOpaque :: [(Word32, String)], dispatchRefusals :: [String]}
  deriving (Eq, Show)

-- | A register's value in the walk: a constant with the instructions it was derived from, the
-- function's entry value of a register, or a word loaded through a path of constant offsets from
-- an entry register's value. `Unwritten`, held under `memory`, marks that no store outside the
-- stack and no call has happened since entry.
data Value = Known Word32 [Origin] | Entry Int | Field Int [Int32] | Unwritten deriving (Eq, Show)

-- | Where a constant comes from: a literal-pool word, an immediate (MOV, MVN, MOVW, MOVT), or an
-- operation the walk models completely (ADD, SUB, AND, ORR, EOR, BIC of an immediate or of a register
-- holding a constant, MOV of a register) on constants. A value is exact when it comes from exact
-- operands through a modelled operation; it is unknown when an operand is unknown or the operation
-- is not modelled. Paths bringing different exact values to a site make an exact set, each member
-- judged as a target; a path bringing an unknown makes the site unknown.
data Origin = Literal Word32 | Immediate Word32 | Arithmetic Word32 deriving (Eq, Ord, Show)

data Found = Target Word32 | Branch Word32 Word32 [Maybe Value] | Indirect Value | Opaque Word32 deriving (Eq, Show)

memory :: A.Reg
memory = A.Reg 16

-- | The image's reference targets (relocations, direct branches and walked transfers, plus the
-- constants calls to declared dispatchers carry) and, of those, the constant-target dispatchers'
-- targets; refused when the dispatcher analysis refuses.
linkedReferences :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String (S.Set Word32, S.Set Word32)
linkedReferences dispatchers exceptions elf = do
  (references, dispatch) <- analyse dispatchers exceptions elf
  case dispatchRefusals dispatch of
    [] -> pure (S.union references (resolved dispatchers dispatch (const True)), resolved dispatchers dispatch (== ConstantTarget))
    refusals -> Left ("dispatcher analysis: " ++ unwords refusals)

-- | The reference targets with every constant a call to a declared dispatcher carries, whether or not
-- the analysis refuses.
referenceSet :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String (S.Set Word32)
referenceSet dispatchers exceptions elf = do
  (references, dispatch) <- analyse dispatchers exceptions elf
  pure (S.union references (resolved dispatchers dispatch (const True)))

resolved :: [Dispatcher] -> Dispatch -> (DispatcherKind -> Bool) -> S.Set Word32
resolved dispatchers dispatch kinds = S.fromList (concat [targets | DispatchCall _ _ name (Resolved targets) _ _ <- dispatchCalls dispatch, any (\d -> dispatcherSymbol d == name && kinds (dispatcherKind d)) dispatchers])

dispatchAnalysis :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String Dispatch
dispatchAnalysis dispatchers exceptions elf = snd <$> analyse dispatchers exceptions elf

describeValue :: Maybe Value -> String
describeValue held = case held of
  Nothing -> "unknown"
  Just (Known constant origins) -> hex constant ++ "(" ++ intercalate "," (map origin origins) ++ ")"
  Just (Entry register) -> "entry-r" ++ show register
  Just (Field register path) -> "field-r" ++ show register ++ concatMap (\offset -> "[" ++ show offset ++ "]") path
  Just Unwritten -> "unwritten"
  where
    origin (Literal address) = "literal@" ++ hex address
    origin (Immediate address) = "immediate@" ++ hex address
    origin (Arithmetic address) = "arithmetic@" ++ hex address

hex :: Word32 -> String
hex address = "0x" ++ let digits = showHex address "" in replicate (8 - length digits) '0' ++ digits

analyse :: [Dispatcher] -> [SiteException] -> E.Elf -> Either String (S.Set Word32, Dispatch)
analyse dispatchers exceptions elf = do
  relocations <- E.addressRelocations elf
  let taken = S.fromList [E.addressTarget relocation | relocation <- relocations, E.addressKind relocation == E.DataReference]
  pure (S.unions (S.fromList (map E.addressTarget relocations) : direct : [S.fromList [target | Target target <- results] | (_, results) <- walked]), dispatch taken)
  where
    globalNames = S.fromList (map E.symbolName (E.globalSymbols elf))
    -- An exported entry: a global defined symbol that is no Rust item.
    exportedNames = S.fromList [E.symbolName symbol | symbol <- E.globalSymbols elf, E.symbolSection symbol `notElem` [E.Undefined,E.Absolute], not (any (`isPrefixOf` E.symbolName symbol) ["_R","_ZN"])]
    functionSymbols = M.fromList [((E.symbolValue symbol,E.symbolSize symbol),E.symbolName symbol) | symbol <- reverse (E.elfSymbols elf), E.symbolKind symbol == E.FunctionSymbol || E.symbolKind symbol == E.OtherSymbol && S.member (E.symbolName symbol) globalNames, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
    functionAt = M.fromList [(start,name) | ((start,_),name) <- M.toList functionSymbols]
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
    -- Each function starts with r0-r3 holding its entry values and memory unwritten.
    initial = M.fromList ((memory,Unwritten) : [(A.Reg n,Entry n) | n <- [0 .. 3]])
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
    -- A load through an entry register or a field path extends the path while memory is unwritten.
    through registers base offset = case (M.lookup memory registers,M.lookup base registers) of
      (Just Unwritten,Just (Entry register)) -> Just (Field register [offset])
      (Just Unwritten,Just (Field register path)) -> Just (Field register (path ++ [offset]))
      _ -> Nothing
    transfer address word instruction before = case instruction of
      A.MoveWide condition destination immediate -> assign condition destination (Just (Known immediate [Immediate address]))
      A.MoveTop condition destination immediate -> assign condition destination (case M.lookup destination before of
        Just (Known low origins) -> Just (Known ((low .&. 0xffff) .|. (immediate `shiftL` 16)) (origins ++ [Immediate address]))
        _ -> Nothing)
      A.DataProcessing condition operation _ destination source operand
        | operation `elem` [A.CMP,A.CMN,A.TST,A.TEQ] -> (before,before)
        | operation == A.MOV, A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.pc -> assign condition destination (M.lookup register before)
        | otherwise -> assign condition destination ((\constant -> Known constant [origin operation operand]) <$> calculate operation (value address before source) (operandValue address before operand))
      A.Load condition A.Word False destination base (A.OffsetImmediate offset) A.OffsetOnly
        | base == A.pc -> let pool = address+8+fromIntegral offset in assign condition destination ((\loaded -> Known loaded [Literal pool]) <$> E.wordAt elf pool)
        | Just held <- through before base offset -> assign condition destination (Just held)
      A.LoadMultiple condition base A.IncrementAfter False registers
        | Just _ <- through before base 0, A.pc `notElem` registers, base `notElem` registers ->
            let after = foldr (\(index,loaded) -> maybe id (M.insert loaded) (through before base (4 * index))) (foldr M.delete before (W.writes address word)) (zip [0 ..] registers)
             in (after,if condition == A.Cond 14 then after else meet before after)
      A.Rejected reason | Just written <- continuingWrites word reason -> let after = foldr M.delete before (memory : written ++ W.writes address word) in (after,after)
      _ -> let after = foldr M.delete before (writes address word instruction) in (after,after)
      where
        origin operation operand = case operand of
          A.Immediate _ | operation `elem` [A.MOV,A.MVN] -> Immediate address
          _ -> Arithmetic address
        assign condition destination result =
          let after = maybe (M.delete destination before) (\held -> M.insert destination held before) result
           in (after,if condition == A.Cond 14 then after else meet before after)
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
    -- What a visit finds: transfer targets; each direct branch to a function start with r0-r3 there
    -- (so calls are matched to dispatchers and forwarders discovered afterwards); indirect transfers
    -- through a register holding an entry value; and other indirect transfers to an unknown target.
    found address instruction before after = case instruction of
      A.Branch _ _ target -> Target target : [Branch address target [M.lookup (A.Reg n) before | n <- [0 .. 3]] | M.member target functionAt]
      A.BranchExchange _ _ register
        | register == A.lr -> []
        | otherwise -> maybe (indirect (M.lookup register before)) (pure . Target) (value address before register)
      A.Load _ _ _ destination base _ _ | destination == A.pc -> maybe [Opaque address | base /= A.sp] (pure . Target) (known after A.pc)
      A.DataProcessing _ _ _ destination _ operand | destination == A.pc -> case known after A.pc of
        Just target -> [Target target]
        Nothing | A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.lr -> indirect (M.lookup register before)
        Nothing -> [Opaque address]
      _ -> []
      where
        indirect (Just held@(Entry _)) = [Indirect held]
        indirect _ = [Opaque address]
    addresses = M.fromList [(E.symbolName symbol,E.symbolValue symbol) | symbol <- E.elfSymbols elf, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
    declared = [(dispatcher,address) | dispatcher <- dispatchers, Just address <- [M.lookup (dispatcherSymbol dispatcher) addresses]]
    byAddress = M.fromList [(address,dispatcher) | (dispatcher,address) <- declared]
    -- A function's declared dispatcher, when it is one.
    ownDeclaration name = lookup name [(dispatcherSymbol dispatcher,dispatcher) | (dispatcher,_) <- declared]
    branches = [(functionSymbols M.! function,site,target,values) | (function,results) <- walked, Branch site target values <- results]
    callsAt = M.fromListWith (++) [((site,target,caller),[values]) | (caller,site,target,values) <- branches, M.member target byAddress]
    judged = [DispatchCall site caller (dispatcherSymbol dispatcher) (except site (judge caller dispatcher helds)) (nub helds) (nub registers) | ((site,target,caller),registers) <- M.toList callsAt, Just dispatcher <- [M.lookup target byAddress], let helds = map (!! dispatcherRegister dispatcher) registers]
    -- A declared site exception takes a call the rules refuse while the site still holds its word.
    exceptionAt = M.fromList [(exceptionSite exception,exception) | exception <- exceptions]
    except site outcome = case (outcome,M.lookup site exceptionAt) of
      (Refused _,Just exception) | M.lookup site code == Just (exceptionWord exception) -> Excepted (exceptionReading exception)
      _ -> outcome
    judge caller dispatcher helds = case dispatcherKind dispatcher of
      _ | all (forwarded caller) helds -> Forwarded
      ConstantTarget | Just constants <- exactSet helds -> Resolved constants
      OwnedTarget
        | Just constants <- exactSet helds, all inCode constants -> Resolved constants
        | Just constants <- exactSet helds -> Refused ("outside-image-code:" ++ unwords (map hex (filter (not . inCode) constants)))
      KernelSlot _ -> KernelInternal
      CallbackTarget provenances | all (fromProvenance caller provenances) helds -> FromProvenance
      _ -> Refused (unwords (map describeValue (nub helds)))
    -- The exact values the paths bring to the site, when every path brings one.
    exactSet helds = if all known' helds then Just (sort (nub [constant | Just (Known constant _) <- helds])) else Nothing
    known' (Just (Known _ _)) = True
    known' _ = False
    inCode address = M.member address code
    forwarded caller held = case (ownDeclaration caller,held) of
      (Just own,Just (Entry register)) -> register == dispatcherRegister own
      _ -> False
    fromProvenance caller provenances held = case held of
      Just (Field register path) -> FieldOf caller register path `elem` provenances
      Just (Entry register) -> ParameterOf caller register `elem` provenances
      Just (Known 0 _) -> NullCallback `elem` provenances
      _ -> False
    -- Every direct branch to a declared dispatcher must have been reached by the walk.
    staticSites = [address | (address,word) <- M.toList code, Just target <- [E.directBranchTarget address word], M.member target byAddress]
    reached = S.fromList (map callSite judged)
    -- A function transferring through an unmodified entry register, then, to a fixed point, any
    -- function passing an unmodified entry register as a discovered dispatcher's target.
    discovered = S.toList (grow (S.fromList [(functionSymbols M.! function,register) | (function,results) <- walked, Indirect (Entry register) <- results]))
    grow found' =
      let byName = M.fromListWith (++) [(name,[register]) | (name,register) <- S.toList found']
          more = S.fromList [(caller,register) | (caller,_,target,values) <- branches, Just name <- [M.lookup target functionAt], targetRegister <- M.findWithDefault [] name byName, Just (Entry register) <- [values !! targetRegister]]
          next = S.union found' more
       in if next == found' then found' else grow next
    declaredSet = sort [(dispatcherSymbol dispatcher,dispatcherRegister dispatcher) | dispatcher <- dispatchers]
    opaque = sort [(site,functionSymbols M.! function) | (function,results) <- walked, Opaque site <- results]
    dispatch taken = Dispatch judged discovered opaque (refusals taken)
    refusals taken
      | null dispatchers && null exceptions = []
      | otherwise =
          ["refused-call:" ++ hex site ++ ":" ++ caller ++ "->" ++ name ++ ":" ++ why | DispatchCall site caller name (Refused why) _ _ <- judged]
          ++ ["unused-site-exception:" ++ hex (exceptionSite exception) | exception <- exceptions, exceptionSite exception `notElem` [site | DispatchCall site _ _ (Excepted _) _ _ <- judged]]
          ++ ["unreached-call:" ++ hex site | site <- staticSites, not (S.member site reached)]
          ++ ["undefined-dispatcher:" ++ dispatcherSymbol dispatcher | dispatcher <- dispatchers, not (M.member (dispatcherSymbol dispatcher) addresses)]
          ++ ["reachable-dispatcher:" ++ dispatcherSymbol dispatcher | (dispatcher,address) <- declared, closedKind (dispatcherKind dispatcher), S.member (dispatcherSymbol dispatcher) exportedNames || S.member address taken]
          ++ ["unexported-provenance-entry:" ++ entry | dispatcher <- dispatchers, CallbackTarget provenances <- [dispatcherKind dispatcher], ParameterOf entry _ <- provenances, not (S.member entry exportedNames)]
          ++ ["undeclared-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- discovered, (name,register) `notElem` declaredSet]
          ++ ["undiscovered-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- declaredSet, (name,register) `notElem` discovered]
    -- Constant- and owned-target dispatchers are judged at every call, so no call may escape the walk:
    -- stock cannot enter them and owned code cannot call them through a taken address.
    closedKind ConstantTarget = True
    closedKind OwnedTarget = True
    closedKind _ = False

allocatedAddress :: E.Elf -> Word32 -> Bool
allocatedAddress elf address = any contains (E.elfSections elf)
  where contains section = E.sectionAllocated section && E.sectionAddress section <= address && toInteger address < toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)
