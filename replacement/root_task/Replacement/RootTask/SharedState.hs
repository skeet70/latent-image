-- | RAM words that retired stock code and live stock code share, and the rulings on them for Root's image.
--
-- An abstract walk of every stock function: a register or stack slot holds a set of constants, or a parameter or loaded
-- word plus an offset. Parameters take the constants every call site passes and a load takes the constants any store put
-- at its address, to a fixed point. Copies and fills with a constant length count as ranges.
module Replacement.RootTask.SharedState
  ( Code, code
  , Boundary (..), Range, Replaced (..), cachedNames
  , Sharing (..), Shared (..), Side (..), Form (..), Unfollowed (..), sharedWords
  , Ruling (..), RulingRow (..), parseRulings
  , Named, named, unplacedIn, violations
  ) where

import qualified A32
import Data.Bits (complement, shiftL, shiftR, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Unsafe as BU
import Data.Char (isSpace)
import Data.List (isPrefixOf)
import qualified Data.IntMap.Strict as IM
import qualified Data.IntSet as IS
import qualified Data.Map.Strict as M
import Data.Maybe (fromMaybe, isJust, isNothing, mapMaybe, maybeToList)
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

-- | From the first address up to the second.
type Range = (Word32, Word32)

within :: Word32 -> [Range] -> Bool
within a = any (\(from, to) -> a >= from && a < to)

-- | The unit's address ranges, whose functions are retired when neither code outside them nor the replacement reaches
-- them, what the replacement takes over, and the ranges of the unit's own tables.
data Boundary = Boundary { unitRanges :: [Range], replaced :: Replaced, ownTables :: [Range] }

-- | Entries of a unit whose other functions may stay, or the whole unit, over which the replacement is linked. Of a whole
-- unit every function is retired, its RAM is followed through the uncached alias too, and `Claimed` words are reported.
data Replaced = Entries [Word32] | Whole deriving (Eq, Show)

-- | A RAM address through the uncached alias as the cached one.
cached :: Word32 -> Word32
cached a = if isRam (a - 0x40000000) then a - 0x40000000 else a

-- | The link's addresses through the cached alias.
cachedNames :: Named -> Named
cachedNames (Named names missed) = Named (IS.map (fromIntegral . cached . fromIntegral) names) missed

data Access = Read | Write deriving (Eq, Ord, Show)

data Base = Constant | Stack | Parameter Int | Loaded Word32 deriving (Eq, Ord, Show)

-- | The values a register may hold; empty when unknown.
type Value = S.Set (Base, Word32)

-- | `steps`: the address moves through a loop or by an index the walk does not know, so `place` is where a block starts.
-- `gone`: how an address without a value was lost.
data Reference = Reference { access :: Access, place :: Value, width :: Word32, at :: Word32, stored :: Value, steps :: Bool, gone :: Maybe Form }

-- | The forms of address the walk does not follow: the result of other arithmetic, a callee's result, a pointer loaded
-- from a place no constant is stored to, an argument no caller passes a constant for, a value kept on the stack through
-- an address, a register with more values than are kept, a copy or fill whose length is not a constant, and a pointer to
-- a retired function in a table the walk did not reach.
data Form = OtherArithmetic | CalleeResult | LoadedPointer | UnknownArgument | StackMemory | TooManyValues | UnknownLength | UnreachedTable
  deriving (Eq, Ord, Show, Enum, Bounded)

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

wordsOf :: Code -> [(Word32, Word32)]
wordsOf stock@(Code images _) = [(base + n, w) | (base, bytes) <- images, n <- offsets bytes, Just w <- [wordAt stock (base + n)]]

-- | Function starts, and those of them something names: call targets, and constants, those given included, that name a push
-- of the link register or an unconditional instruction after a function's end. A push nothing names starts one too.
starts :: Code -> [Word32] -> (IS.IntSet, IS.IntSet)
starts stock given = (IS.union pushes used, used)
  where
    inside = isJust . wordAt stock
    rows = wordsOf stock
    pushes = IS.fromList [fromIntegral a | (a, w) <- rows, push w, not (inData stock a)]
    push w = w .&. 0xffff4000 == 0xe92d4000
    called = IS.fromList [fromIntegral t | (a, w) <- rows, w .&. 0xff000000 == 0xeb000000, not (inData stock a), Just t <- [A32.directTarget a w], inside t, not (inData stock t)]
    used = IS.union called (IS.filter begin (IS.union (IS.fromList (map fromIntegral given)) pointed))
    begin a = IS.member a pushes || ends a && not (inData stock (fromIntegral a)) && not (inEarlier a)
    -- Whether a function that starts before `a` runs past it.
    inEarlier a = case IS.lookupLT a sure of
      Just f -> endOf stock (fromIntegral f) (maybe (fromIntegral a + 0x1000) fromIntegral (IS.lookupGT a sure)) > fromIntegral a
      Nothing -> False
    sure = IS.union pushes called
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

-- | `lost` says why a register without a value has none; `loose` holds the registers whose value leaves out an index.
data Walk = Walk { registers :: !(IM.IntMap Value), lost :: !(IM.IntMap Form), loose :: !IS.IntSet, slots :: !(M.Map Word32 Value), seen :: [Reference], made :: [Call], leaves :: [Target] }

walk :: Code -> Word32 -> Word32 -> Function
walk stock from end = Function (reverse (seen final)) (reverse (made final)) (leaves final)
  where
    skipped = tables stock from end
    entry = Walk (IM.fromList ((13, S.singleton (Stack, 0)) : [(i, S.singleton (Parameter i, 0)) | i <- [0 .. 3]])) IM.empty IS.empty M.empty [] [] []
    final = foldl' step entry [(a, w) | a <- [from, from + 4 .. end - 4], a `S.notMember` skipped, Just w <- [wordAt stock a]]
    step state (a, w) = instruction state a (A32.decode a w)
    get s (A32.Reg r) = IM.findWithDefault S.empty r (registers s)
    set (A32.Reg r) value s = s { registers = IM.insert r value (registers s) }
    -- `value`, or `form` for its absence.
    put (A32.Cond c) form r value s
      | S.null value = lose (A32.Cond c) form [r] s
      | c == 14 = tight r (set r value s)
      | S.null (get s r) = set r value s
      | otherwise = let both = join (get s r) value in if S.null both then lose (A32.Cond 14) TooManyValues [r] s else set r both s
    tight (A32.Reg r) s = s { loose = IS.delete r (loose s) }
    loosen (A32.Reg r) s = s { loose = IS.insert r (loose s) }
    isLoose s (A32.Reg r) = IS.member r (loose s)
    follow n d s = if isLoose s n then loosen d else id
    reason s (A32.Reg r) = IM.findWithDefault StackMemory r (lost s)
    -- A conditional instruction leaves the old value possible.
    lose (A32.Cond c) form rs s
      | c /= 14, any (not . S.null . get s) rs = s
      | otherwise = s { registers = foldl' (\m (A32.Reg r) -> IM.delete r m) (registers s) rs
                      , lost = foldl' (\m (A32.Reg r) -> IM.insert r form m) (lost s) rs
                      , loose = foldl' (\m (A32.Reg r) -> IS.delete r m) (loose s) rs }
    instruction s a decoded = case decoded of
      A32.MoveWide c d v -> put c OtherArithmetic d (constant v) s
      A32.MoveTop c d v ->
        let value = S.fromList [(Constant, o .&. 0xffff .|. v `shiftL` 16) | o <- constants (get s d)]
         in put c OtherArithmetic d value s { leaves = map Formed (constants value) ++ leaves s }
      A32.DataProcessing c A32.MOV _ d _ (A32.Immediate v) -> put c OtherArithmetic d (constant v) s
      A32.DataProcessing c A32.MOV _ d _ (A32.ShiftedImmediate m A32.LSL 0) -> follow m d s (put c (reason s m) d (get s m) s)
      A32.DataProcessing c A32.ADD _ d n (A32.Immediate v) -> follow n d s (put c (reason s n) d (move v (get s n)) s)
      A32.DataProcessing c A32.SUB _ d n (A32.Immediate v) -> follow n d s (put c (reason s n) d (move (negate v) (get s n)) s)
      A32.DataProcessing c op _ d n (A32.ShiftedImmediate m A32.LSL by) | op `elem` [A32.ADD, A32.SUB] ->
        let (value, whole) = summed s (op == A32.ADD) n m by
         in (if whole && not (isLoose s n || isLoose s m) then id else loosen d) (put c OtherArithmetic d value s)
      A32.DataProcessing c op _ d _ _ | op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN] -> lose c OtherArithmetic [d] s
      A32.ZeroExtend c d _ _ _ -> lose c OtherArithmetic [d] s
      A32.Multiply c d _ _ _ -> lose c OtherArithmetic [d] s
      A32.Compute c ds -> lose c OtherArithmetic ds s
      A32.ReadStatus c d -> lose c OtherArithmetic [d] s
      A32.Load c A32.Word _ d n (A32.OffsetImmediate o) A32.OffsetOnly | n == A32.pc ->
        let word = wordAt stock (a + 8 + fromIntegral o) in put c LoadedPointer d (maybe S.empty constant word) s { leaves = map Formed (maybeToList word) ++ leaves s }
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
    call target s = (lose (A32.Cond 14) CalleeResult (map A32.Reg [0, 1, 2, 3, 12, 14]) s)
      { made = Call target (IM.fromList [(i, get s (A32.Reg i)) | i <- [0 .. 3]]) : made s }
    note reference s = s { seen = reference : seen s }
    -- The value of `n` plus or minus `m` shifted, and whether it is whole. Without a constant on one side the pointer of
    -- the two stands for the sum. A constant pointer indexed by an argument is kept beside the sum.
    summed s up n m by
      | [v] <- constants vm, S.size vm == 1, not (S.null vn) = (move ((if up then id else negate) (v `shiftL` by)) vn, True)
      | up, by == 0, [v] <- constants vn, S.size vn == 1, not (S.null vm) =
          if v >= 0x100000 then (S.insert (Constant, v) (move v vm), False) else (move v vm, True)
      | rank vn > 0, rank vn >= (if up && by == 0 then rank vm else 0) = (vn, False)
      | up, by == 0, rank vm > 0 = (vm, False)
      | otherwise = (S.empty, False)
      where vn = get s n; vm = get s m
    rank value
      | S.null value = 0 :: Int
      | otherwise = minimum [case base of Constant -> if by >= 0x100000 then 4 else 0; Stack -> 3; Loaded _ -> 2; Parameter _ -> 1 | (base, by) <- S.toList value]
    transfer s a kind c wide d n o mode
      | any ((== Stack) . fst) (S.toList place') = case (S.toList place', whole) of
          ([(Stack, slot)], True)
            | kind == Read -> maybe (lose c StackMemory [d] s) (\v -> put c StackMemory d v s) (M.lookup slot (slots s))
            | otherwise -> s { slots = M.insert slot (if c == A32.Cond 14 then get s d else join (M.findWithDefault S.empty slot (slots s)) (get s d)) (slots s) }
          _ -> if kind == Read then lose c StackMemory [d] s else s
      | otherwise = writeback (loaded (note (Reference kind place' bytes a (if kind == Read then S.empty else get s d) moving lostHow) s))
      where
        (sum', whole) = case o of
          A32.OffsetImmediate by -> (move (fromIntegral by) (get s n), True)
          A32.OffsetRegister up r A32.LSL by -> summed s up n r by
          A32.OffsetRegister {} -> (if rank (get s n) > 0 then get s n else S.empty, False)
        place' = if mode == A32.PostIndexed then get s n else sum'
        index = case o of A32.OffsetRegister _ r _ _ -> [r]; _ -> []
        moving = not whole || mode /= A32.OffsetOnly || any (isLoose s) (n : index) || any (`IS.member` varying a) [r | A32.Reg r <- n : index]
        lostHow = if S.null place' then Just (if S.null (get s n) then reason s n else OtherArithmetic) else Nothing
        bytes = case wide of A32.Byte -> 1; A32.Half -> 2; A32.Word -> 4; A32.Dual -> 8
        loaded t
          | kind == Write = t
          | bytes == 4, not (S.null place') = put c LoadedPointer d (S.singleton (Loaded a, 0)) t
          | otherwise = lose c (if bytes == 4 then LoadedPointer else OtherArithmetic) [d] t
        writeback t
          | mode == A32.OffsetOnly = t
          | S.null sum' = lose c OtherArithmetic [n] t
          | otherwise = set n sum' t
    -- The registers that change on each turn of a loop around `a`: those that count, and what is computed from them.
    varying a = IS.unions [registers' | (top, bottom, registers') <- loops, top <= a, a <= bottom]
    loops = [ (t, a, turning t a) | (a, w) <- decodable, A32.Branch _ False t <- [A32.decode a w], t <= a, t >= from ]
    decodable = [(a, w) | a <- [from, from + 4 .. end - 4], a `S.notMember` skipped, Just w <- [wordAt stock a]]
    turning top bottom = grow (IS.fromList (concatMap counts inside) `IS.difference` reloaded)
      where
        inside = [A32.decode a w | (a, w) <- decodable, a >= top, a <= bottom]
        reloaded = IS.fromList [d | A32.MoveWide (A32.Cond 14) (A32.Reg d) _ <- inside]
        grow set' = let more = IS.union set' (IS.fromList [d | A32.DataProcessing _ op _ (A32.Reg d) (A32.Reg n) operand <- inside, op `notElem` [A32.TST, A32.TEQ, A32.CMP, A32.CMN], any (`IS.member` set') ([n | op /= A32.MOV] ++ [m | A32.ShiftedImmediate (A32.Reg m) _ _ <- [operand]])] `IS.difference` reloaded)
                    in if more == set' then set' else grow more
        counts instruction' = case instruction' of
          A32.DataProcessing _ op _ (A32.Reg d) (A32.Reg n) _ | op `elem` [A32.ADD, A32.SUB], d == n, d /= 13 -> [d]
          A32.Load _ _ _ _ (A32.Reg n) _ mode | mode /= A32.OffsetOnly, n /= 13 -> [n]
          A32.Store _ _ _ (A32.Reg n) _ mode | mode /= A32.OffsetOnly, n /= 13 -> [n]
          A32.LoadMultiple _ (A32.Reg n) _ True _ | n /= 13 -> [n]
          A32.StoreMultiple _ (A32.Reg n) _ True _ | n /= 13 -> [n]
          _ -> []
    block s a kind n mode back rs
      | any ((== Stack) . fst) (S.toList base) = s
      | otherwise = (if back then set n (move (if up then total else negate total) base) else id) loaded
      where
        base = get s n
        total = 4 * fromIntegral (length rs)
        up = mode `elem` [A32.IncrementAfter, A32.IncrementBefore]
        first = case mode of
          A32.IncrementAfter -> 0; A32.IncrementBefore -> 4; A32.DecrementBefore -> negate total; A32.DecrementAfter -> 4 - total
        moving = isLoose s n || (case n of A32.Reg r -> IS.member r (varying a))
        lostHow = if S.null base then Just (reason s n) else Nothing
        noted = foldl' (\t (i, r) -> note (Reference kind (move (first + 4 * i) base) 4 a (if kind == Read then S.empty else get s r) moving lostHow) t) s (zip [0 ..] rs)
        loaded = if kind == Read then lose (A32.Cond 14) LoadedPointer rs noted else noted

-- | How retired and live code share a word: retired code writes what live code reads, live code writes what retired code
-- reads, or both. Live code uses a claimed word, the replacement names it, and retired code did not use it.
data Sharing = RetiredToLive | LiveToRetired | BothWays | Claimed deriving (Eq, Ord, Show)

-- | `startsBlock`: an access to the word goes on from it by steps the walk does not count.
data Shared = Shared { sharedAt :: Word32, sharing :: Sharing, startsBlock :: Bool, retiredUsers, liveUsers :: [Word32] } deriving (Eq, Show)

-- | Whose code an access is in: retired stock code, live stock code in the unit or outside it, or the replacement.
data Side = Retired | LiveInUnit | LiveElsewhere | Replacement deriving (Eq, Ord, Show, Enum, Bounded)

-- | An access at `site` whose address the walk does not know. A copy or fill is named by the function that calls it.
data Unfollowed = Unfollowed { side :: Side, form :: Form, site :: Word32 } deriving (Eq, Show)

type Constants = IM.IntMap IS.IntSet

-- | Every shared RAM word of the unit, in address order, and the stock accesses the walk could not place.
sharedWords :: Code -> Boundary -> Named -> ([Shared], [Unfollowed])
sharedWords stock (Boundary unit taken ownRanges) (Named names _) = (mapMaybe classify (IM.toAscList uses), missed)
  where
    (begins, roots) = starts stock (entries ++ retained)
    retained = [fromIntegral v | taken /= Whole, v <- IS.toList names, inUnit v, v .&. 3 == 0]
    entries = case taken of Entries given -> given; Whole -> []
    plain = if taken == Whole then fromIntegral . cached . fromIntegral else id :: Int -> Int
    functions = IM.fromDistinctAscList (zipWith function order (map Just (drop 1 order) ++ [Nothing]))
    order = IS.toAscList begins
    function f next = (f, walk stock (fromIntegral f) (endOf stock (fromIntegral f) (limit f next)))
    limit f = maybe (fromIntegral f + 0x1000) fromIntegral
    owner t = IS.lookupLE (fromIntegral t) begins
    inUnit f = fromIntegral f `within` unit
    live = reach IS.empty (filter (not . inUnit) (IS.toAscList roots) ++ filter (`IS.member` begins) (map fromIntegral retained))
    reach done [] = done
    reach done (f : rest)
      | IS.member f done || fromIntegral f `elem` entries || taken == Whole && inUnit f = reach done rest
      | otherwise = reach (IS.insert f done) (concatMap leads (maybe [] targets (IM.lookup f functions)) ++ rest)
    leads (BranchTo t) = maybeToList (owner t)
    leads (Formed v) | IS.member (fromIntegral v) begins = [fromIntegral v]
                     | otherwise = table (0 :: Int) v
    -- The functions a table names, and those of the tables it points to. A table runs until code begins, or a dozen words
    -- pass without a pointer.
    table depth from = entry (0 :: Int) (0 :: Int) from
      where
        entry n gap a = case wordAt stock a of
          Just v | n < 600, gap < 12, IS.notMember (fromIntegral a) begins -> case () of
            _ | IS.member (fromIntegral v) begins -> fromIntegral v : entry (n + 1) 0 (a + 4)
              | isNothing (wordAt stock v) -> entry (n + 1) (gap + 1) (a + 4)
              | a `within` ownRanges -> []
              | otherwise -> (if depth < 2 && n < 80 then table (depth + 1) v else []) ++ entry (n + 1) 0 (a + 4)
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
            IS.unions [ IS.union (shifted by (IM.findWithDefault IS.empty c held)) (shifted by (literal c)) | c <- map plain $ IS.toList (solve passed held (depth + 1) g source) ]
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
      | access r == Write, width r == 4, not (IS.null values) = (passed, foldl' keep held (filter (isRam . fromIntegral) (map plain $ IS.toList (solve passed held 0 f (place r)))))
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
    direct f body = if IM.member f bulk then S.empty else S.fromList [(access r, i, o, width r, steps r) | r <- references body, (Parameter i, o) <- S.toList (place r)]
    grow 0 known = known
    grow n known = let next = IM.mapWithKey (through known) functions in if fmap S.size next == fmap S.size known then known else grow (n - 1) next
    through known f body
      | IM.member f bulk = S.empty
      | otherwise = foldl' (\mine c -> if S.size mine > 600 then mine else S.union mine (called known c)) (known IM.! f) (calls body)
    called known (Call (Right t) given) = S.fromList
      [ (kind, i, o + by, bytes, moving) | (kind, j, by, bytes, moving) <- effects known (fromIntegral t) given, (Parameter i, o) <- S.toList (IM.findWithDefault S.empty j given) ]
    called _ _ = S.empty
    effects known t given = case IM.lookup t bulk of
      Just (to, source, count) ->
        [ (kind, j, 0, bytes, moving) | let lengths = lengthsOf count given, (bytes, moving) <- if null lengths then [(4, True)] else [(maximum lengths, False)]
                                      , (kind, j) <- (Write, to) : [(Read, j) | j <- maybeToList source] ]
      Nothing -> S.toList (IM.findWithDefault S.empty t known)

    lengthsOf count given = [v | v <- constants (IM.findWithDefault S.empty count given), v > 0, v < 0x4000]

    -- Every access whose address has no value once the walk has settled, and every copy or fill without a length.
    missed = [ Unfollowed side form pc | (f, body) <- IM.toList functions, let side = sideOf f
             , (form, pc) <- concatMap (unplaced f) (references body) ++ [(UnknownLength, fromIntegral f) | Call (Right t) given <- calls body, Just (_, _, count) <- [IM.lookup (fromIntegral t) bulk], null (lengthsOf count given)] ] ++ orphans
    -- Retired functions that a word outside every function and outside the task's own tables names. Code that walks such a
    -- table in a way `table` does not would keep them live.
    orphans = [ Unfollowed Retired UnreachedTable (fromIntegral a) | (a, v) <- pointerWords, inUnit v, IS.member v begins, IS.notMember v live, fromIntegral v `notElem` entries
              , not (fromIntegral a `within` ownRanges), not (inBody a) ]
    pointerWords = [(fromIntegral a :: Int, fromIntegral v) | (a, v) <- wordsOf stock, v .&. 3 == 0, v `within` unit]
    inBody a = maybe False (\(f, _) -> a < bodyEnd f) (IM.lookupLE a functions)
    bodyEnd f = fromIntegral (endOf stock (fromIntegral f) (maybe (fromIntegral f + 0x1000) fromIntegral (IS.lookupGT f begins)))
    unplaced f r = case gone r of
      Just form -> [(form, at r)]
      Nothing | IS.null (solve parameters memory 0 f (place r)) -> [(if any (isParameter . fst) (S.toList (place r)) then UnknownArgument else LoadedPointer, at r)]
              | otherwise -> []
    isParameter base = case base of Parameter _ -> True; _ -> False
    sideOf f | not (inUnit f) = LiveElsewhere
             | IS.member f live = LiveInUnit
             | otherwise = Retired
    claims = IS.map (.&. complement 3) (let Named cachedOnes _ = cachedNames (Named names []) in cachedOnes)
    blocks = IS.fromList (concat (IM.elems (IM.mapWithKey (\f body -> [fromIntegral (a .&. 0xfffffffc) | (_, a, _, True) <- reaching f body]) functions)))
    uses = IM.filterWithKey (\c _ -> isRam (fromIntegral c)) (IM.fromListWith merge (concat (IM.elems (IM.mapWithKey touched functions))))
    merge (a, b, c, d) (e, g, h, i) = (IS.union a e, IS.union b g, IS.union c h, IS.union d i)
    touched f body
      | inUnit f && not (IS.member f live) = rows (\kind -> if kind == Write then (IS.singleton f, IS.empty, IS.empty, IS.empty) else (IS.empty, IS.singleton f, IS.empty, IS.empty))
      | otherwise = rows (\kind -> if kind == Write then (IS.empty, IS.empty, IS.singleton f, IS.empty) else (IS.empty, IS.empty, IS.empty, IS.singleton f))
      where
        rows side = [ (fromIntegral w, side kind) | (kind, from, bytes, _) <- reaching f body, isRam from, w <- [from .&. 0xfffffffc, (from .&. 0xfffffffc) + 4 .. from + bytes - 1] ]
    reaching f body = own ++ passedOn
      where
        fixed value = map (fromIntegral . plain) (IS.toList (solve parameters memory 0 f (S.filter (global . fst) value)))
        global base = case base of Constant -> True; Loaded _ -> True; _ -> False
        own = [(access r, a, width r, steps r) | r <- references body, a <- fixed (place r)]
        passedOn = [ (kind, a + by, bytes, moving) | Call target given <- calls body, t <- callees (parameters, memory) f target
                   , (kind, j, by, bytes, moving) <- effects summaries t given, a <- fixed (IM.findWithDefault S.empty j given) ]
    classify (c, (rw, rr, lw, lr)) = case (shares rw lr, shares lw rr) of
      (True, True) -> Just (row BothWays)
      (True, False) -> Just (row RetiredToLive)
      (False, True) -> Just (row LiveToRetired)
      _ | taken == Whole, IS.member c claims, not (IS.null (IS.union lw lr)), IS.null (IS.union rw rr) -> Just (row Claimed)
      _ -> Nothing
      where
        shares a b = not (IS.null a) && not (IS.null b)
        row kind = Shared (fromIntegral c) kind (IS.member c blocks) (list (IS.union rw rr)) (list (IS.union lw lr))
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
    kind k = maybe (Left ("unknown kind " ++ k)) Right (lookup k [("A", RetiredToLive), ("B", LiveToRetired), ("A+B", BothWays), ("C", Claimed)])
    decide d = maybe (Left ("unknown ruling " ++ d)) Right (lookup d [("maintained", Maintained), ("read in place", ReadInPlace), ("not needed", NotNeeded)])
    hex text = case readHex (drop 2 text) of
      [(v, "")] | "0x" `isPrefixOf` text -> Right v
      _ -> Left ("not an address: " ++ text)

-- | The addresses an image names, and its accesses whose address the reading does not know. Those on its own stack and to
-- its literals are left out.
data Named = Named IS.IntSet [Unfollowed]

-- | The addresses in the image's words and in its disassembly: constants its code forms or loads, those plus an offset,
-- and branch targets.
named :: B.ByteString -> String -> Named
named image disassembly = Named (IS.fromList (map fromIntegral (inWords ++ found))) (reverse missed)
  where
    inWords = [w | n <- offsets image, Just w <- [wordAt (code [(0, image)] []) n]]
    decoded = map instructionOf (lines disassembly)
    literals = IM.fromList [(fromIntegral at', v) | Just (Line at' ".word" operands _) <- decoded, [(v, _)] <- [readHex (drop 2 operands)]] :: IM.IntMap Word32
    (_, _, found, missed) = foldl' line (M.empty, atEntry, [], []) decoded
    atEntry = M.fromList [("r" ++ show n, UnknownArgument) | n <- [0 .. 3 :: Int]]
    -- Constants held in registers and why the others have none; both start afresh at a label.
    line (_, _, names', gone') Nothing = (M.empty, atEntry, names', gone')
    line (held, why, names', gone') (Just (Line from full operands comment))
      | op == "movw", Just v <- immediate operands = (M.insert r v held, why, names', gone')
      | op == "movt", Just v <- immediate operands, Just low <- M.lookup r held = forms (v `shiftL` 16 .|. low .&. 0xffff)
      | op == "ldr", Just v <- comment >>= \at' -> IM.lookup (fromIntegral at') literals = forms v
      | op `elem` ["mov", "movs"], [_, from'] <- fields, take 1 from' /= "#" =
          (M.alter (const (M.lookup from' held)) r held, M.alter (const (M.lookup from' why)) r why, names', gone')
      | take 2 op == "bl", '0' : 'x' : digits <- operands, (v, _) : _ <- readHex digits = afterCall (v : names')
      | take 3 op == "blx" = afterCall names'
      | take 1 op == "b", '0' : 'x' : digits <- operands, (v, _) : _ <- readHex digits = (held, why, v : names', gone')
      | op `elem` ["add", "adds", "sub", "subs"], Just by <- immediate operands, Just base <- M.lookup source held =
          forms (if take 3 op == "add" then base + by else base - by)
      | otherwise = (foldr M.delete held written, foldr (`M.insert` way) why written, accesses ++ names', unplaced ++ gone')
      where
        op = takeWhile (/= '.') full
        fields = map trim (split operands)
        r = concat (take 1 fields)
        source = concat (take 1 [name | name <- drop 1 fields, take 1 name /= "#"] ++ [r])
        forms v = (M.insert r v held, why, v : names', gone')
        afterCall more = (foldr M.delete held clobbered, foldr (`M.insert` CalleeResult) why clobbered, more, gone')
        clobbered = ["r0", "r1", "r2", "r3", "r12", "lr"]
        loads = take 3 op == "ldr" || take 3 op == "ldm"
        written | take 3 op == "ldm" = listed
                | op == "ldrd" = take 2 fields
                | take 3 op `elem` ["str", "stm", "cmp", "cmn", "tst", "teq"] || op `elem` ["push", "pop"] || take 1 op == "b" || take 2 op == "cb" || take 2 op == "it" || take 1 op == "v" = []
                | otherwise = [r]
        way = if loads then LoadedPointer else OtherArithmetic
        listed = map trim (split (takeWhile (/= '}') (drop 1 (dropWhile (/= '{') operands))))
        base' | '[' : inner <- dropWhile (/= '[') operands = Just (takeWhile (`notElem` ",]") inner, drop 1 (dropWhile (/= ',') (takeWhile (/= ']') inner)))
              | take 3 op `elem` ["ldm", "stm"] = Just (filter (/= '!') r, "")
              | otherwise = Nothing
        accesses = [base + fromMaybe 0 (immediate rest) | Just (name, rest) <- [base'], Just base <- [M.lookup name held]]
        unplaced = [ Unfollowed Replacement (M.findWithDefault StackMemory name why) from
                   | take 1 op /= "p", Just (name, _) <- [base'], name `notElem` ["sp", "pc"], M.notMember name held ]
    split text = case break (== ',') text of
      (one, _ : rest) -> one : split rest
      (one, []) -> [one]
    immediate text = case drop 1 (dropWhile (/= '#') text) of
      '-' : digits -> negate <$> number digits
      digits -> number digits
    number text = case text of
      '0' : 'x' : digits | (n, _) : _ <- readHex digits -> Just n
      _ | (digits@(_ : _), _) <- span (`elem` ['0' .. '9']) text -> Just (read digits)
      _ -> Nothing

unplacedIn :: Named -> [Unfollowed]
unplacedIn (Named _ missed) = missed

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
violations rulings (Named every _) shared = concatMap judge shared ++ [show' (firstWord r) ++ " has a ruling and is not shared" | r <- rulings, not (any (`covered` r) (map sharedAt shared))]
  where
    names = IS.filter (isRam . fromIntegral) every
    covered a r = a >= firstWord r && a <= lastWord r
    judge (Shared a kind block _ _) = case filter (covered a) rulings of
      [] -> [show' a ++ " (" ++ show kind ++ ") has no ruling"]
      r : _ -> [show' a ++ " is shared " ++ show kind ++ ", which its ruling does not cover" | kind `notElem` covers r]
        ++ [show' a ++ " is ruled " ++ show (ruling r) ++ " and Root names no address in its range" | ruling r /= NotNeeded, not (namedWithin r)]
        ++ [show' a ++ " starts a block and its ruling covers one word" | block, firstWord r == lastWord r]
        ++ [show' a ++ " is ruled Maintained and Root does not name it" | ruling r == Maintained, firstWord r == lastWord r, not (isNamed a)]
    below a = IS.lookupLE (fromIntegral a + 3) names
    isNamed a = maybe False (>= fromIntegral a) (below a)
    namedWithin r = maybe False (>= fromIntegral (firstWord r)) (below (lastWord r))
    show' a = "0x" ++ showHex a ""
