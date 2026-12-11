module LinkedReferences
  ( linkedReferences
  , allocatedAddress
  , Dispatcher (..)
  , DispatcherKind (..)
  , Provenance (..)
  , Outcome (..)
  , DispatchCall (..)
  , Dispatch (..)
  , dispatchAnalysis
  ) where

import qualified A32 as A
import qualified ArmElf as E
import Data.Bits ((.&.), (.|.), complement, shiftL, xor)
import Data.Int (Int32)
import Data.List (isPrefixOf, nub, sort, sortOn)
import qualified Data.Map.Strict as M
import Data.Maybe (isJust)
import qualified Data.Set as S
import Data.Word (Word32)
import RegisterWalk (continuingWrites, walkStates)
import qualified StackWalk as W

-- | An owned function that receives a stock address in `dispatcherRegister` and transfers to it.
-- A constant-target dispatcher's every call carries a constant there (a stock target the image
-- reaches), or, inside a declared dispatcher of the same kind, that dispatcher's own entry value
-- of its target register (forwarding). A callback dispatcher calls back an address stock
-- registered at run time: its every call carries a word loaded unmodified from a declared field
-- of the calling function's descriptor argument, or forwards as above.
data Dispatcher = Dispatcher {dispatcherSymbol :: String, dispatcherRegister :: Int, dispatcherKind :: DispatcherKind}
  deriving (Eq, Show)

data DispatcherKind = ConstantTarget | CallbackTarget [Provenance] deriving (Eq, Show)

-- | A callback dispatcher's caller and the descriptor field its target comes from: entry register
-- `provenanceRegister` of `provenanceCaller`, byte offset `provenanceOffset`.
data Provenance = Provenance {provenanceCaller :: String, provenanceRegister :: Int, provenanceOffset :: Int32}
  deriving (Eq, Show)

data Outcome = Resolved [Word32] | Forwarded | FromDescriptor | Refused String deriving (Eq, Show)

data DispatchCall = DispatchCall {callSite :: Word32, callCaller :: String, callDispatcher :: String, callOutcome :: Outcome}
  deriving (Eq, Show)

-- | Every call to a declared dispatcher with its outcome, the dispatchers the walk discovers (a
-- function with an indirect transfer through an unmodified entry register, with that register),
-- and the refusals: a refused call, a call the walk never reached, a declared dispatcher the
-- image does not define, and any difference between the discovered and declared sets.
data Dispatch = Dispatch {dispatchCalls :: [DispatchCall], dispatchDiscovered :: [(String, Int)], dispatchRefusals :: [String]}
  deriving (Eq, Show)

-- | A register's value in the walk: a constant, the function's entry value of a register, or a
-- word loaded from a constant offset of an entry register's value.
data Value = Known Word32 | Entry Int | Field Int Int32 deriving (Eq, Show)

data Found = Target Word32 | Call Word32 Word32 (Maybe Value) | Indirect Value deriving (Eq, Show)

-- | The image's reference targets: relocations, direct branches and walked transfers, plus, when
-- dispatchers are declared, the constants their calls carry; refused when the dispatcher analysis
-- refuses.
linkedReferences :: [Dispatcher] -> E.Elf -> Either String (S.Set Word32)
linkedReferences dispatchers elf = do
  (references, dispatch) <- analyse dispatchers elf
  case dispatchRefusals dispatch of
    [] -> pure (S.union references (S.fromList (concat [targets | DispatchCall _ _ _ (Resolved targets) <- dispatchCalls dispatch])))
    refusals -> Left ("dispatcher analysis: " ++ unwords refusals)

dispatchAnalysis :: [Dispatcher] -> E.Elf -> Either String Dispatch
dispatchAnalysis dispatchers elf = snd <$> analyse dispatchers elf

analyse :: [Dispatcher] -> E.Elf -> Either String (S.Set Word32, Dispatch)
analyse dispatchers elf = do
  relocations <- E.addressRelocations elf
  pure (S.unions (S.fromList (map E.addressTarget relocations) : direct : [S.fromList [target | Target target <- results] | (_, results) <- walked]), dispatch)
  where
    globalNames = S.fromList (map E.symbolName (E.globalSymbols elf))
    functionSymbols = M.fromList [((E.symbolValue symbol,E.symbolSize symbol),E.symbolName symbol) | symbol <- reverse (E.elfSymbols elf), E.symbolKind symbol == E.FunctionSymbol || E.symbolKind symbol == E.OtherSymbol && S.member (E.symbolName symbol) globalNames, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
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
    -- Each function starts with r0-r3 holding its entry values.
    initial = M.fromList [(A.Reg n,Entry n) | n <- [0 .. 3]]
    walk (start,size) = walkStates meet initial step [start]
      where
        inside address = start <= address && toInteger address < toInteger start + toInteger size && M.member address code
        step address registers = case M.lookup address code of
          Just word | inside address ->
            let instruction = A.decode address word
                (taken,after) = transfer address word instruction registers
             in (filter (inside . fst) (successors address word instruction registers taken after), found address instruction registers taken)
          _ -> ([],[])
    meet left right = M.filterWithKey (\register held -> M.lookup register right == Just held) left
    known registers register = case M.lookup register registers of
      Just (Known constant) -> Just constant
      _ -> Nothing
    value address registers register
      | register == A.pc = Just (address+8)
      | otherwise = known registers register
    transfer address word instruction before = case instruction of
      A.MoveWide condition destination immediate -> assign condition destination (Known <$> Just immediate)
      A.MoveTop condition destination immediate -> assign condition destination ((\low -> Known ((low .&. 0xffff) .|. (immediate `shiftL` 16))) <$> known before destination)
      A.DataProcessing condition operation _ destination source operand
        | operation `elem` [A.CMP,A.CMN,A.TST,A.TEQ] -> (before,before)
        | operation == A.MOV, A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.pc -> assign condition destination (M.lookup register before)
        | otherwise -> assign condition destination (Known <$> calculate operation (value address before source) (operandValue address before operand))
      A.Load condition A.Word False destination base (A.OffsetImmediate offset) A.OffsetOnly
        | base == A.pc -> assign condition destination (Known <$> E.wordAt elf (address+8+fromIntegral offset))
        | Just (Entry register) <- M.lookup base before -> assign condition destination (Just (Field register offset))
      A.LoadMultiple condition base A.IncrementAfter False registers
        | Just (Entry register) <- M.lookup base before, A.pc `notElem` registers, base `notElem` registers ->
            let after = foldr (\(index,loaded) -> M.insert loaded (Field register (4 * index))) (foldr M.delete before (W.writes address word)) (zip [0 ..] registers)
             in (after,if condition == A.Cond 14 then after else meet before after)
      A.Rejected reason | Just written <- continuingWrites word reason -> let after = foldr M.delete before (written ++ W.writes address word) in (after,after)
      _ -> let after = foldr M.delete before (writes address word instruction) in (after,after)
      where
        assign condition destination result =
          let after = maybe (M.delete destination before) (\held -> M.insert destination held before) result
           in (after,if condition == A.Cond 14 then after else meet before after)
    writes address word instruction = W.writes address word ++ case instruction of
      A.Load _ _ _ _ base _ indexing | indexing /= A.OffsetOnly -> [base]
      A.Store _ _ _ base _ indexing | indexing /= A.OffsetOnly -> [base]
      A.LoadMultiple _ base _ True _ -> [base]
      A.StoreMultiple _ base _ True _ -> [base]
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
    -- What a visit finds: transfer targets, each direct branch with the value of the register the
    -- branch target's dispatcher declaration names (every direct branch, so calls are matched to
    -- dispatchers afterwards), and indirect transfers through a register holding an entry value.
    found address instruction before after = case instruction of
      A.Branch _ _ target -> Target target : [Call address target (M.lookup (A.Reg register) before) | Just register <- [M.lookup target registerAt]]
      A.BranchExchange _ _ register
        | register == A.lr -> []
        | otherwise -> maybe (indirect (M.lookup register before)) (pure . Target) (value address before register)
      A.Load _ _ _ destination _ _ _ | destination == A.pc -> maybe [] (pure . Target) (known after A.pc)
      A.DataProcessing _ _ _ destination _ operand | destination == A.pc -> case known after A.pc of
        Just target -> [Target target]
        Nothing | A.ShiftedImmediate register A.LSL 0 <- operand, register /= A.lr -> indirect (M.lookup register before)
        Nothing -> []
      _ -> []
    indirect (Just held@(Entry _)) = [Indirect held]
    indirect _ = []
    addresses = M.fromList [(E.symbolName symbol,E.symbolValue symbol) | symbol <- E.elfSymbols elf, E.symbolSize symbol > 0, E.symbolSection symbol /= E.Undefined, E.symbolSection symbol /= E.Absolute]
    declared = [(dispatcher,address) | dispatcher <- dispatchers, Just address <- [M.lookup (dispatcherSymbol dispatcher) addresses]]
    byAddress = M.fromList [(address,dispatcher) | (dispatcher,address) <- declared]
    registerAt = M.map dispatcherRegister byAddress
    -- A function's declared dispatcher, when it is one.
    ownDeclaration name = lookup name [(dispatcherSymbol dispatcher,dispatcher) | (dispatcher,_) <- declared]
    callsAt = M.fromListWith (++) [((site,target,caller),[held]) | (function,results) <- walked, let caller = functionSymbols M.! function, Call site target held <- results, M.member target byAddress]
    judged = [DispatchCall site caller (dispatcherSymbol dispatcher) (judge caller dispatcher helds) | ((site,target,caller),helds) <- M.toList callsAt, Just dispatcher <- [M.lookup target byAddress]]
    judge caller dispatcher helds
      | all isKnown helds, ConstantTarget <- dispatcherKind dispatcher = Resolved (sort (nub [constant | Just (Known constant) <- helds]))
      | all (forwarded caller dispatcher) helds = Forwarded
      | CallbackTarget provenances <- dispatcherKind dispatcher, all (fromDescriptor caller provenances) helds = FromDescriptor
      | otherwise = Refused (show (nub helds))
    isKnown (Just (Known _)) = True
    isKnown _ = False
    forwarded caller dispatcher held = case (ownDeclaration caller,held) of
      (Just own,Just (Entry register)) -> register == dispatcherRegister own && sameKind (dispatcherKind own) (dispatcherKind dispatcher)
      _ -> False
    sameKind ConstantTarget ConstantTarget = True
    sameKind (CallbackTarget _) (CallbackTarget _) = True
    sameKind _ _ = False
    fromDescriptor caller provenances held = case held of
      Just (Field register offset) -> Provenance caller register offset `elem` provenances
      _ -> False
    -- Every direct branch to a declared dispatcher must have been reached by the walk.
    staticSites = [address | (address,word) <- M.toList code, Just target <- [E.directBranchTarget address word], M.member target byAddress]
    reached = S.fromList [site | DispatchCall site _ _ _ <- judged]
    discovered = sort (nub [(functionSymbols M.! function,register) | (function,results) <- walked, Indirect (Entry register) <- results])
    declaredSet = sort [(dispatcherSymbol dispatcher,dispatcherRegister dispatcher) | dispatcher <- dispatchers]
    refusals
      | null dispatchers = []
      | otherwise =
          ["refused-call:" ++ hex site ++ ":" ++ caller ++ "->" ++ name ++ ":" ++ why | DispatchCall site caller name (Refused why) <- judged]
          ++ ["unreached-call:" ++ hex site | site <- staticSites, not (S.member site reached)]
          ++ ["undefined-dispatcher:" ++ dispatcherSymbol dispatcher | dispatcher <- dispatchers, not (M.member (dispatcherSymbol dispatcher) addresses)]
          ++ ["undeclared-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- discovered, (name,register) `notElem` declaredSet]
          ++ ["undiscovered-dispatcher:" ++ name ++ ":r" ++ show register | (name,register) <- declaredSet, (name,register) `notElem` discovered]
    dispatch = Dispatch judged discovered refusals
    hex address = "0x" ++ showHex8 address
    showHex8 address = let digits = "0123456789abcdef" in [digits !! fromIntegral ((address `div` (16 ^ shift)) `mod` 16) | shift <- [7,6 .. 0 :: Int]]

allocatedAddress :: E.Elf -> Word32 -> Bool
allocatedAddress elf address = any contains (E.elfSections elf)
  where contains section = E.sectionAllocated section && E.sectionAddress section <= address && toInteger address < toInteger (E.sectionAddress section) + toInteger (E.sectionSize section)
