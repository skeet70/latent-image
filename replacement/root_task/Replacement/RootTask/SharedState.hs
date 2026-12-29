-- | RAM words that retired stock code and live stock code share, and the rulings on them for Root's image.
--
-- An abstract walk of every stock function: a register or stack slot holds a set of constants, or a parameter or loaded
-- word plus an offset. Parameters take the constants every call site passes and a load takes the constants any store put
-- at its address, to a fixed point. Copies and fills with a constant length count as ranges.
module Replacement.RootTask.SharedState
  ( Code, code
  , Boundary (..)
  , Sharing (..), Shared (..), sharedWords
  , Ruling (..), RulingRow (..), parseRulings
  , Named, named, violations
  ) where

import qualified A32
import Data.Bits (shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Unsafe as BU
import Data.Char (isSpace)
import Data.List (isPrefixOf)
import qualified Data.IntMap.Strict as IM
import qualified Data.IntSet as IS
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isJust, mapMaybe, maybeToList)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)

-- | Code and constants by load address, and the spans among them that hold no code.
data Code = Code [(Word32, B.ByteString)] (IM.IntMap Word32)

code :: [(Word32, B.ByteString)] -> [(Word32, Word32)] -> Code
code images spans = Code images (IM.fromList [(fromIntegral from, to) | (from, to) <- spans])

inData :: Code -> Word32 -> Bool
inData (Code _ spans) a = maybe False ((> a) . snd) (IM.lookupLE (fromIntegral a) spans)

wordAt :: Code -> Word32 -> Maybe Word32
wordAt (Code images _) at = case [(base, bytes) | (base, bytes) <- images, at >= base, at - base + 4 <= size bytes] of
  (base, bytes) : _ | at .&. 3 == 0 ->
    let byte n = fromIntegral (BU.unsafeIndex bytes (fromIntegral (at - base) + n)) :: Word32
     in Just (byte 0 .|. byte 1 `shiftL` 8 .|. byte 2 `shiftL` 16 .|. byte 3 `shiftL` 24)
  _ -> Nothing

size :: B.ByteString -> Word32
size = fromIntegral . B.length

-- | The offsets of an image's words.
offsets :: B.ByteString -> [Word32]
offsets bytes = [fromIntegral (4 * n) | n <- [0 .. B.length bytes `div` 4 - 1]]

-- | The unit's address range, whose functions are retired when neither code outside it nor the replacement reaches them,
-- its entries that the replacement takes over, and the range of the task's own tables.
data Boundary = Boundary { unitStart, unitEnd :: Word32, replacedEntries :: [Word32], ownTables :: (Word32, Word32) }

data Access = Read | Write deriving (Eq, Ord, Show)

data Base = Constant | Stack | Parameter Int | Loaded Word32 deriving (Eq, Ord, Show)

-- | The values a register may hold; empty when unknown.
type Value = S.Set (Base, Word32)

data Reference = Reference { access :: Access, place :: Value, width :: Word32, at :: Word32, stored :: Value }

-- | The callee, or the register holding it, and r0 to r3.
data Call = Call (Either Value Word32) (IM.IntMap Value)

data Function = Function { references :: [Reference], calls :: [Call], targets :: [Target] }

-- | A branch out of a function, or a constant it forms or loads.
data Target = BranchTo Word32 | Formed Word32

most :: Int
most = 24

join :: Value -> Value -> Value
join a b = let both = S.union a b in if S.size both <= most then both else S.empty

move :: Word32 -> Value -> Value
move by = S.map (fmap (+ by))

constants :: Value -> [Word32]
constants value = [offset | (Constant, offset) <- S.toList value]

isRam :: Word32 -> Bool
isRam a = a >= 0x89ec00 && a < 0xa71a00 || a >= 0x1600000 && a < 0x1800000

-- | Destination, source and count arguments of stock's byte copies and fills.
bulk :: IM.IntMap (Int, Maybe Int, Int)
bulk = IM.fromList ([(entry, (0, Just 1, 2)) | entry <- [0x4357c, 0x722054, 0x721b40]] ++ [(entry, (0, Nothing, 2)) | entry <- [0x742154, 0x7221c8]])

-- | Function starts, and those of them something names: call targets, and constants, those given included, that name a push
-- of the link register or an unconditional instruction after a function's end. A push nothing names starts one too.
starts :: Code -> [Word32] -> (IS.IntSet, IS.IntSet)
starts stock@(Code images _) given = (IS.union pushes used, used)
  where
    inside = isJust . wordAt stock
    rows = [(base + n, w) | (base, bytes) <- images, n <- offsets bytes, Just w <- [wordAt stock (base + n)]]
    pushes = IS.fromList [fromIntegral a | (a, w) <- rows, push w, not (inData stock a)]
    push w = w .&. 0xffff4000 == 0xe92d4000
    called = IS.fromList [fromIntegral t | (a, w) <- rows, w .&. 0xff000000 == 0xeb000000, not (inData stock a), Just t <- [A32.directTarget a w], inside t, not (inData stock t)]
    used = IS.union called (IS.filter begin (IS.union (IS.fromList (map fromIntegral given)) pointed))
    begin a = IS.member a pushes || ends a && not (inData stock (fromIntegral a))
    pointed = IS.fromList [fromIntegral v | ((a, w), (_, top)) <- zip rows (drop 1 rows), v <- [w | IS.notMember (fromIntegral a) labels] ++ pair w top, v .&. 3 == 0, inside v]
    -- The words of jump tables, which name labels.
    labels = IS.fromList [fromIntegral at' | (a, w) <- rows, w .&. 0x0ffffff0 == 0x079ff100, at' <- takeWhile (near a) [a + 8, a + 12 ..]]
    near a at' = maybe False (\t -> t > a && t < a + 0x4000 && t .&. 3 == 0) (wordAt stock at')
    pair low high
      | low .&. 0x0ff00000 == 0x03000000, high .&. 0x0ff00000 == 0x03400000, field low == field high = [half high `shiftL` 16 .|. half low]
      | otherwise = []
    field w = w `shiftR` 12 .&. 15
    half w = w `shiftR` 4 .&. 0xf000 .|. w .&. 0xfff
    ends a = maybe False ((== 14) . (`shiftR` 28)) (wordAt stock (fromIntegral a)) && case wordAt stock (fromIntegral a - 4) of
      Just w -> w == 0xe12fff1e || w .&. 0xffff8000 == 0xe8bd8000 || w .&. 0xff000000 == 0xea000000
      Nothing -> False

-- | The words of jump tables in a function, which are not instructions.
tables :: Code -> Word32 -> Word32 -> S.Set Word32
tables stock from end = S.fromList (concat [entries (a + 8) | a <- [from, from + 4 .. end - 4], Just w <- [wordAt stock a], w .&. 0x0ffffff0 == 0x079ff100])
  where entries = takeWhile (\a -> a < end && maybe False (\w -> w >= from && w < end) (wordAt stock a)) . iterate (+ 4)

-- | The end of the function at `from`: past the first unconditional exit that no earlier branch or jump table passes over,
-- or `limit`.
endOf :: Code -> Word32 -> Word32 -> Word32
endOf stock from limit = go from from
  where
    go far a
      | a >= limit = limit
      | otherwise = case wordAt stock a of
          Nothing -> a
          Just w | w .&. 0x0ffffff0 == 0x079ff100, entries <- takeWhile inside (map (wordAt stock) [a + 8, a + 12 ..]), not (null entries) ->
                     go (maximum (far : [t | Just t <- entries])) (a + 8 + 4 * fromIntegral (length entries))
                 | w .&. 0x0ffffff0 == 0x008ff100 -> go (max far (a + 12 + 4 * cases (a - 4))) (a + 4)
                 | A32.Branch c False t <- A32.decode a w, t > a, t < limit -> next (max far t) (c == A32.Cond 14)
                 | otherwise -> next far (leaves' (A32.decode a w))
      where
        next far' exits = if exits && a >= far' then a + 4 else go far' (a + 4)
    inside = maybe False (\t -> t > from && t < limit && t .&. 3 == 0)
    -- The highest case of `addls pc, pc, rN, lsl #2`, from the compare before it.
    cases a = head' [v | at' <- [a, a - 4 .. a - 16], Just w <- [wordAt stock at'], A32.DataProcessing _ A32.CMP _ _ _ (A32.Immediate v) <- [A32.decode at' w]]
    head' = foldr const 0
    leaves' instruction = case instruction of
      A32.BranchExchange (A32.Cond 14) False _ -> True
      A32.Branch (A32.Cond 14) False _ -> True
      A32.LoadMultiple (A32.Cond 14) _ _ _ rs -> A32.pc `elem` rs
      A32.Load (A32.Cond 14) _ _ rt _ _ _ -> rt == A32.pc
      _ -> False

data Walk = Walk { registers :: !(IM.IntMap Value), slots :: !(M.Map Word32 Value), seen :: [Reference], made :: [Call], leaves :: [Target] }

walk :: Code -> Word32 -> Word32 -> Function
walk stock from end = Function (reverse (seen final)) (reverse (made final)) (leaves final)
  where
    skipped = tables stock from end
    entry = Walk (IM.fromList ((13, S.singleton (Stack, 0)) : [(i, S.singleton (Parameter i, 0)) | i <- [0 .. 3]])) M.empty [] [] []
    final = foldl' step entry [(a, w) | a <- [from, from + 4 .. end - 4], a `S.notMember` skipped, Just w <- [wordAt stock a]]
    step state (a, w) = instruction state a (A32.decode a w)
    get s (A32.Reg r) = IM.findWithDefault S.empty r (registers s)
    set (A32.Reg r) value s = s { registers = IM.insert r value (registers s) }
    put (A32.Cond c) r value s = set r (if c == 14 then value else join (get s r) value) s
    clear rs s = s { registers = foldl' (\m (A32.Reg r) -> IM.delete r m) (registers s) rs }
    instruction s a decoded = case decoded of
      A32.MoveWide c d v -> put c d (constant v) s
      A32.MoveTop _ d v ->
        let value = S.fromList [(Constant, o .&. 0xffff .|. v `shiftL` 16) | o <- constants (get s d)]
         in set d value s { leaves = map Formed (constants value) ++ leaves s }
      A32.DataProcessing c A32.MOV _ d _ (A32.Immediate v) -> put c d (constant v) s
      A32.DataProcessing c A32.MOV _ d _ (A32.ShiftedImmediate m A32.LSL 0) -> put c d (get s m) s
      A32.DataProcessing c A32.ADD _ d n (A32.Immediate v) -> put c d (move v (get s n)) s
      A32.DataProcessing c A32.SUB _ d n (A32.Immediate v) -> put c d (move (negate v) (get s n)) s
      A32.DataProcessing _ op _ d _ _ | op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN] -> clear [d] s
      A32.ZeroExtend _ d _ _ _ -> clear [d] s
      A32.Multiply _ d _ _ _ -> clear [d] s
      A32.Compute _ ds -> clear ds s
      A32.ReadStatus _ d -> clear [d] s
      A32.Load c A32.Word _ d n (A32.OffsetImmediate o) A32.OffsetOnly | n == A32.pc ->
        let word = wordAt stock (a + 8 + fromIntegral o) in put c d (maybe S.empty constant word) s { leaves = map Formed (maybeToList word) ++ leaves s }
      A32.Load c wide _ d n o mode -> transfer s a Read c wide d n o mode
      A32.Store c wide d n o mode -> transfer s a Write c wide d n o mode
      A32.StoreMultiple _ n _ True rs | n == A32.sp -> set n (move (negate (4 * fromIntegral (length rs))) (get s n)) s
      A32.LoadMultiple _ n _ True _ | n == A32.sp -> s
      A32.LoadMultiple _ n mode back rs -> block s a Read n mode back rs
      A32.StoreMultiple _ n mode back rs -> block s a Write n mode back rs
      A32.Branch _ link t
        | link || t < from || t >= end -> call (Right t) s { leaves = BranchTo t : leaves s }
      A32.BranchExchange _ True r -> call (Left (get s r)) s
      _ -> s
    constant v = S.singleton (Constant, v)
    call target s = (clear (map A32.Reg [0, 1, 2, 3, 12, 14]) s)
      { made = Call target (IM.fromList [(i, get s (A32.Reg i)) | i <- [0 .. 3]]) : made s }
    note reference s = s { seen = reference : seen s }
    transfer s a kind c wide d n o mode = case displacement s o of
      Nothing -> if kind == Read then clear [d] s else s
      Just by
        | [(Stack, slot)] <- S.toList place' ->
            if kind == Read then put c d (M.findWithDefault S.empty slot (slots s)) s
            else s { slots = M.insert slot (if c == A32.Cond 14 then get s d else join (M.findWithDefault S.empty slot (slots s)) (get s d)) (slots s) }
        | otherwise -> writeback (loaded (note (Reference kind place' bytes a (if kind == Read then S.empty else get s d)) s))
        where
          place' = if mode == A32.PostIndexed then get s n else move by (get s n)
          bytes = case wide of A32.Byte -> 1; A32.Half -> 2; A32.Word -> 4; A32.Dual -> 8
          loaded t
            | kind == Write = t
            | bytes == 4, not (S.null place') = put c d (S.singleton (Loaded a, 0)) t
            | otherwise = put c d S.empty t
          writeback t = if mode == A32.OffsetOnly then t else set n (move by (get s n)) t
    displacement s o = case o of
      A32.OffsetImmediate by -> Just (fromIntegral by)
      A32.OffsetRegister up r A32.LSL by | [v] <- constants (get s r) -> Just ((if up then id else negate) (v `shiftL` by))
      _ -> Nothing
    block s a kind n mode back rs
      | any ((== Stack) . fst) (S.toList base) = s
      | otherwise = (if back then set n (move (if up then total else negate total) base) else id) loaded
      where
        base = get s n
        total = 4 * fromIntegral (length rs)
        up = mode `elem` [A32.IncrementAfter, A32.IncrementBefore]
        first = case mode of
          A32.IncrementAfter -> 0; A32.IncrementBefore -> 4; A32.DecrementBefore -> negate total; A32.DecrementAfter -> 4 - total
        noted = foldl' (\t (i, r) -> note (Reference kind (move (first + 4 * i) base) 4 a (if kind == Read then S.empty else get s r)) t) s (zip [0 ..] rs)
        loaded = if kind == Read then clear rs noted else noted

-- | How retired and live code share a word: retired code writes what live code reads, live code writes what retired code
-- reads, or both.
data Sharing = RetiredToLive | LiveToRetired | BothWays deriving (Eq, Ord, Show)

data Shared = Shared { sharedAt :: Word32, sharing :: Sharing, retiredUsers, liveUsers :: [Word32] } deriving (Eq, Show)

type Constants = IM.IntMap IS.IntSet

-- | Every shared RAM word of the unit, in address order.
sharedWords :: Code -> Boundary -> Named -> [Shared]
sharedWords stock (Boundary low high entries (tablesFrom, tablesTo)) (Named names) = mapMaybe classify (IM.toAscList uses)
  where
    (begins, roots) = starts stock (entries ++ retained)
    retained = [fromIntegral v | v <- IS.toList names, inUnit v, v .&. 3 == 0]
    functions = IM.fromDistinctAscList (zipWith function order (map Just (drop 1 order) ++ [Nothing]))
    order = IS.toAscList begins
    function f next = (f, walk stock (fromIntegral f) (endOf stock (fromIntegral f) (limit f next)))
    limit f = maybe (fromIntegral f + 0x1000) fromIntegral
    owner t = IS.lookupLE (fromIntegral t) begins
    inUnit f = fromIntegral f >= low && fromIntegral f < high
    live = reach IS.empty (filter (not . inUnit) (IS.toAscList roots) ++ filter (`IS.member` begins) (map fromIntegral retained))
    reach done [] = done
    reach done (f : rest)
      | IS.member f done || fromIntegral f `elem` entries = reach done rest
      | otherwise = reach (IS.insert f done) (concatMap leads (maybe [] targets (IM.lookup f functions)) ++ rest)
    leads (BranchTo t) = maybeToList (owner t)
    leads (Formed v) | IS.member (fromIntegral v) begins = [fromIntegral v]
                     | otherwise = table (0 :: Int) v
    -- The functions a table of pointers and small numbers names, and those of the tables it points to.
    table depth from = entry (0 :: Int) from
      where
        entry n a = case wordAt stock a of
          Just v | n < 600 -> case () of
            _ | IS.member (fromIntegral v) begins -> fromIntegral v : entry (n + 1) (a + 4)
              | v < 0x10000 -> entry (n + 1) (a + 4)
              | depth < 2, a < tablesFrom || a >= tablesTo, isJust (wordAt stock v) -> (if n < 80 then table (depth + 1) v else []) ++ entry (n + 1) (a + 4)
              | otherwise -> []
          _ -> []
    loads = IM.fromList [(fromIntegral (at r), (f, place r)) | (f, body) <- IM.toList functions, r <- references body, access r == Read, width r == 4]

    solve :: M.Map (Int, Int) IS.IntSet -> Constants -> Int -> Int -> Value -> IS.IntSet
    solve passed held depth f value = IS.unions (map one (S.toList value))
      where
        one (base, by) = case base of
          Constant -> IS.singleton (fromIntegral by)
          Stack -> IS.empty
          Parameter i -> shifted by (M.findWithDefault IS.empty (f, i) passed)
          Loaded pc | depth < 3, Just (g, source) <- IM.lookup (fromIntegral pc) loads ->
            IS.unions [ IS.union (shifted by (IM.findWithDefault IS.empty c held)) (shifted by (literal c)) | c <- IS.toList (solve passed held (depth + 1) g source) ]
          _ -> IS.empty
        literal c = let a = fromIntegral c in if isRam a then IS.empty else maybe IS.empty (IS.singleton . fromIntegral) (nonzero =<< wordAt stock (a .&. 0xfffffffc))
        nonzero v = if v == 0 then Nothing else Just v
        shifted by = IS.map (\v -> fromIntegral (fromIntegral v + by :: Word32))

    (parameters, memory) = settle (7 :: Int) (M.empty, IM.empty)
    settle 0 state = state
    settle turns state = let next = IM.foldlWithKey' turn state functions in if next == state then state else settle (turns - 1) next
    turn state f body = foldl' (passing f) (foldl' (storing f) state (references body)) (calls body)
    pointersOf passed held f = IS.filter (>= 0x100000) . solve passed held 0 f
    storing f state@(passed, held) r
      | access r == Write, width r == 4, not (IS.null values) = (passed, foldl' keep held (filter (isRam . fromIntegral) (IS.toList (solve passed held 0 f (place r)))))
      | otherwise = state
      where
        values = pointersOf passed held f (stored r)
        keep m c = let old = IM.findWithDefault IS.empty c m in if IS.size old >= most then m else IM.insert c (IS.union old values) m
    passing f state (Call target given) = foldl' into state [t | t <- callees state f target, IM.member t functions]
      where into s@(passed, held) t = (foldl' (argument t s) passed (IM.toList given), held)
            argument t (passed, held) m (i, value) =
              let old = M.findWithDefault IS.empty (t, i) m
                  values = pointersOf passed held f value
               in if IS.size old >= 64 || IS.isSubsetOf values old then m else M.insert (t, i) (IS.union old values) m
    callees (passed, held) f = either (IS.toList . solve passed held 0 f) (pure . fromIntegral)

    -- What a function does through its parameters, its callees included.
    summaries = grow (8 :: Int) (IM.mapWithKey direct functions)
    direct f body = if IM.member f bulk then S.empty else S.fromList [(access r, i, o, width r) | r <- references body, (Parameter i, o) <- S.toList (place r)]
    grow 0 known = known
    grow n known = let next = IM.mapWithKey (through known) functions in if fmap S.size next == fmap S.size known then known else grow (n - 1) next
    through known f body
      | IM.member f bulk = S.empty
      | otherwise = foldl' (\mine c -> if S.size mine > 600 then mine else S.union mine (called known c)) (known IM.! f) (calls body)
    called known (Call (Right t) given) = S.fromList
      [ (kind, i, o + by, bytes) | (kind, j, by, bytes) <- effects known (fromIntegral t) given, (Parameter i, o) <- S.toList (IM.findWithDefault S.empty j given) ]
    called _ _ = S.empty
    effects known t given = case IM.lookup t bulk of
      Just (to, source, count) ->
        [ (kind, j, 0, bytes) | bytes <- take 1 [v | v <- constants (IM.findWithDefault S.empty count given), v > 0, v < 0x4000], (kind, j) <- (Write, to) : [(Read, j) | j <- maybeToList source] ]
      Nothing -> S.toList (IM.findWithDefault S.empty t known)

    uses = IM.filterWithKey (\c _ -> isRam (fromIntegral c)) (IM.fromListWith merge (concat (IM.elems (IM.mapWithKey touched functions))))
    merge (a, b, c, d) (e, g, h, i) = (IS.union a e, IS.union b g, IS.union c h, IS.union d i)
    touched f body
      | inUnit f && not (IS.member f live) = rows (\kind -> if kind == Write then (IS.singleton f, IS.empty, IS.empty, IS.empty) else (IS.empty, IS.singleton f, IS.empty, IS.empty))
      | otherwise = rows (\kind -> if kind == Write then (IS.empty, IS.empty, IS.singleton f, IS.empty) else (IS.empty, IS.empty, IS.empty, IS.singleton f))
      where
        rows side = [ (fromIntegral w, side kind) | (kind, from, bytes) <- own ++ passedOn, isRam from, w <- [from .&. 0xfffffffc, (from .&. 0xfffffffc) + 4 .. from + bytes - 1] ]
        fixed value = map fromIntegral (IS.toList (solve parameters memory 0 f (S.filter (global . fst) value)))
        global base = case base of Constant -> True; Loaded _ -> True; _ -> False
        own = [(access r, a, width r) | r <- references body, a <- fixed (place r)]
        passedOn = [ (kind, a + by, bytes) | Call target given <- calls body, t <- callees (parameters, memory) f target
                   , (kind, j, by, bytes) <- effects summaries t given, a <- fixed (IM.findWithDefault S.empty j given) ]
    classify (c, (rw, rr, lw, lr)) = case (shares rw lr, shares lw rr) of
      (True, True) -> Just (row BothWays)
      (True, False) -> Just (row RetiredToLive)
      (False, True) -> Just (row LiveToRetired)
      _ -> Nothing
      where
        shares a b = not (IS.null a) && not (IS.null b)
        row kind = Shared (fromIntegral c) kind (list (IS.union rw rr)) (list (IS.union lw lr))
        list = map fromIntegral . IS.toList

data Ruling = Maintained | ReadInPlace | NotNeeded deriving (Eq, Show)

data RulingRow = RulingRow { firstWord, lastWord :: Word32, covers :: [Sharing], ruling :: Ruling } deriving (Eq, Show)

-- | The rulings file: a head line, then first word, last word, kinds, ruling and reason in tab-separated columns.
parseRulings :: String -> Either String [RulingRow]
parseRulings = traverse row . drop 1 . lines
  where
    row line = case columns line of
      [from, to, kinds, decision, reason] | any (not . isSpace) reason -> RulingRow <$> hex from <*> hex to <*> traverse kind (words kinds) <*> decide decision
      _ -> Left ("not a ruling: " ++ line)
    columns line = case break (== '\t') line of
      (column, _ : rest) -> column : columns rest
      (column, []) -> [column]
    kind k = maybe (Left ("unknown kind " ++ k)) Right (lookup k [("A", RetiredToLive), ("B", LiveToRetired), ("A+B", BothWays)])
    decide d = maybe (Left ("unknown ruling " ++ d)) Right (lookup d [("maintained", Maintained), ("read in place", ReadInPlace), ("not needed", NotNeeded)])
    hex text = case readHex (drop 2 text) of
      [(v, "")] | "0x" `isPrefixOf` text -> Right v
      _ -> Left ("not an address: " ++ text)

-- | The addresses an image names.
newtype Named = Named IS.IntSet

-- | The addresses in the image's words and in its disassembly: constants its code forms or loads, those plus an offset,
-- and branch targets.
named :: B.ByteString -> String -> Named
named image disassembly = Named (IS.fromList (map fromIntegral (inWords ++ inCode)))
  where
    inWords = [w | n <- offsets image, Just w <- [wordAt (code [(0, image)] []) n]]
    decoded = map instructionOf (lines disassembly)
    literals = IM.fromList [(fromIntegral at', v) | Just (Line at' ".word" operands _) <- decoded, [(v, _)] <- [readHex (drop 2 operands)]] :: IM.IntMap Word32
    inCode = snd (foldl' line (M.empty, []) decoded)
    line (_, found) Nothing = (M.empty, found)
    line (held, found) (Just (Line _ full operands comment))
      | op == "movw", Just v <- immediate operands = (M.insert r v held, found)
      | op == "movt", Just v <- immediate operands, Just low <- M.lookup r held = forms (v `shiftL` 16 .|. low .&. 0xffff)
      | op == "ldr", Just v <- comment >>= \from -> IM.lookup (fromIntegral from) literals = forms v
      | take 1 op == "b", '0' : 'x' : digits <- operands, (v, _) : _ <- readHex digits = (held, v : found)
      | op `elem` ["add", "adds", "sub", "subs"], Just by <- immediate operands, Just base <- M.lookup source held =
          forms (if take 3 op == "add" then base + by else base - by)
      | otherwise = (if any (`isPrefixOf` op) writers then M.delete r held else held, accesses ++ found)
      where
        op = takeWhile (/= '.') full
        fields = map trim (split operands)
        r = concat (take 1 fields)
        source = concat (take 1 [name | name <- drop 1 fields, take 1 name /= "#"] ++ [r])
        forms v = (M.insert r v held, v : found)
        accesses = [base + by | '[' : inner <- [dropWhile (/= '[') operands], (name, rest) <- [span (`notElem` ",]") inner], Just base <- [M.lookup name held], by <- [fromMaybe 0 (immediate rest)]]
    split text = case break (== ',') text of
      (one, _ : rest) -> one : split rest
      (one, []) -> [one]
    writers = ["ldr", "add", "sub", "mov", "orr", "and", "lsl", "mvn", "uxt", "sxt"]
    immediate text = case drop 1 (dropWhile (/= '#') text) of
      '-' : digits -> negate <$> number digits
      digits -> number digits
    number text = case text of
      '0' : 'x' : digits | (n, _) : _ <- readHex digits -> Just n
      _ | (digits@(_ : _), _) <- span (`elem` ['0' .. '9']) text -> Just (read digits)
      _ -> Nothing

-- | A disassembly line: its address, mnemonic, operands and the address its comment names.
data Line = Line Word32 String String (Maybe Word32)

instructionOf :: String -> Maybe Line
instructionOf text = case break (== ':') (dropWhile (== ' ') text) of
  (address, ':' : rest) | [(from, "")] <- readHex address, '\t' : body <- dropWhile (/= '\t') rest ->
    let (mnemonic, operands) = break (== '\t') body
        (plain, comment) = break (== '@') (drop 1 operands)
     in Just (Line from (trim mnemonic) (trim plain) (case dropWhile (`elem` "@ ") comment of
          '0' : 'x' : digits | (v, _) : _ <- readHex digits -> Just v
          _ -> Nothing))
  _ -> Nothing

trim :: String -> String
trim = strip . strip where strip = reverse . dropWhile isSpace

-- | Shared words without a ruling that covers them, rulings the image does not bear out, and rulings on no shared word.
violations :: [RulingRow] -> Named -> [Shared] -> [String]
violations rulings (Named every) shared = concatMap judge shared ++ [show' (firstWord r) ++ " has a ruling and is not shared" | r <- rulings, not (any (`within` r) (map sharedAt shared))]
  where
    names = IS.filter (isRam . fromIntegral) every
    within a r = a >= firstWord r && a <= lastWord r
    judge (Shared a kind _ _) = case filter (within a) rulings of
      [] -> [show' a ++ " (" ++ show kind ++ ") has no ruling"]
      r : _ -> [show' a ++ " is shared " ++ show kind ++ ", which its ruling does not cover" | kind `notElem` covers r]
        ++ [show' a ++ " is ruled " ++ show (ruling r) ++ " and Root names neither it nor its block" | ruling r /= NotNeeded, not (inBlock a)]
        ++ [show' a ++ " is ruled Maintained and Root does not name it" | ruling r == Maintained, firstWord r == lastWord r, not (isNamed a)]
    below a = IS.lookupLE (fromIntegral a + 3) names
    isNamed a = maybe False (>= fromIntegral a) (below a)
    inBlock a = maybe False (>= fromIntegral a - 0x800) (below a)
    show' a = "0x" ++ showHex a ""
