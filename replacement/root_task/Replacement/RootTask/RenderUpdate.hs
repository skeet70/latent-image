-- | The render unit (`//replacement/saclac:render-s2`) relinked with the settings bank's single-access loads and stores, over
-- the unit every image since K6T holds.
module Replacement.RootTask.RenderUpdate
  ( RenderLink (..)
  , Row (..)
  , UpdatedUnit (..)
  , updateRender
  ) where

import Control.Monad (forM, unless)
import Data.Bits (shiftL, shiftR, (.&.))
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as C
import Data.List (isInfixOf)
import qualified Data.Map.Strict as M
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.PropertyService.Placement (Carrier (..), GuestAddress (..))
import Replacement.RootTask.InPlace (applyChanges)
import Replacement.RootTask.NandGuards (Change (..), wordAt)
import Replacement.RootTask.Settings (Stock, newReferences)
import qualified Replacement.Saclac.RenderUnit as RenderUnit

-- | A link's `.bin` and its `llvm-nm --print-size` listing.
data RenderLink = RenderLink {linkBody :: B.ByteString, linkSymbols :: B.ByteString}

-- | A stock word that enters the unit.
data Row = Row {rowSite, rowOld, rowNew :: Word32}

data UpdatedUnit = UpdatedUnit
  { updateChanges :: [Change]
  , updateRows :: [Row]
  , updateExtent :: (Word32, Word32)
  , updateResized :: [(String, Word32, Word32)]  -- ^ symbol, old size, new size
  , updateAdded :: [(String, Word32)]
  , updateGrowth :: Word32 }

-- | The functions the fix changes, and the one it adds, by a part of their mangled names.
resized, added :: [String]
resized = ["8write_atNt", "ValueBitsE4load", "ValueBitsE5store", "6memory13read_halfword"]
added = ["ValueBitsE7replace"]

codeGrowth :: Word32
codeGrowth = 124

-- | The parent must hold the old link and its rows, and reach the unit nowhere else. The new link must keep the extent and
-- differ from the old one in the named functions alone.
updateRender :: Stock -> RenderLink -> RenderLink -> B.ByteString -> Either String UpdatedUnit
updateRender stock old new parent = do
  oldSymbols <- symbolsOf old
  newSymbols <- symbolsOf new
  let address symbols name = maybe (Left ("the render link lacks " ++ name)) (Right . fst) (M.lookup (name, 0) symbols)
  start <- address oldSymbols "__render_body_start"
  end <- address oldSymbols "__render_body_end"
  newExtent <- (,) <$> address newSymbols "__render_body_start" <*> address newSymbols "__render_body_end"
  let size = fromIntegral (end - start)
      at base bytes = B.take size (B.drop (fromIntegral base) bytes)
  unless (newExtent == (start, end) && B.length (linkBody old) == size && B.length (linkBody new) == size) $
    Left "the two render links do not fill the same extent"
  unless (at start parent == linkBody old) $ Left "the parent does not hold the old render link"
  rows <- forM RenderUnit.unitRows $ \row -> do
    before <- address oldSymbols (RenderUnit.rowTarget row) >>= RenderUnit.rowBranch row
    after <- address newSymbols (RenderUnit.rowTarget row) >>= RenderUnit.rowBranch row
    unless (wordAt parent (RenderUnit.rowAddress row) == before) $ Left ("the parent does not enter the old render link at " ++ hex (RenderUnit.rowAddress row))
    pure (RenderUnit.rowStock row, Row (RenderUnit.rowAddress row) before after)
  let unentered = applyChanges parent [Change (rowSite row) (rowOld row) word | (word, row) <- rows]
  case newReferences [Carrier (GuestAddress start) (GuestAddress end)] [] mempty stock unentered of
    [] -> pure ()
    found -> Left ("the parent refers into the render unit outside its rows:\n" ++ unlines (take 20 found))
  (sizes, extra) <- sameFunctions (functionNames old) start (linkBody old, oldSymbols) (linkBody new, newSymbols)
  growth <- (-) <$> codeEnd new <*> codeEnd old
  unless (growth == codeGrowth) $ Left ("the render link's code grows by " ++ show growth ++ " bytes, not " ++ show codeGrowth)
  let body = [Change (start + o) before after | o <- [0, 4 .. end - start - 4], let before = wordAt (linkBody old) o, let after = wordAt (linkBody new) o, before /= after]
      entries = [Change (rowSite row) (rowOld row) (rowNew row) | (_, row) <- rows, rowOld row /= rowNew row]
  pure (UpdatedUnit (body ++ entries) (map snd rows) (start, end) sizes extra growth)

-- | Symbols by name and occurrence.
type Symbols = M.Map (String, Int) (Word32, Word32)

symbolsOf :: RenderLink -> Either String Symbols
symbolsOf link = do
  rows <- forM (C.lines (linkSymbols link)) $ \line -> case map C.unpack (C.words line) of
    [at, size, _, name] -> (,) name <$> ((,) <$> hexNumber at <*> hexNumber size)
    [at, _, name] -> (\address -> (name, (address, 0))) <$> hexNumber at
    _ -> Left "a render symbol row is malformed"
  pure (snd (foldl count (M.empty, M.empty) rows))
  where
    count (seen, held) (name, value) = let n = M.findWithDefault 0 name seen in (M.insert name (n + 1 :: Int) seen, M.insert (name, n) value held)

functionNames :: RenderLink -> S.Set String
functionNames link = S.fromList [C.unpack name | [_, _, kind, name] <- map C.words (C.lines (linkSymbols link)), C.unpack kind `elem` ["t", "T"]]

-- | The end of the last function.
codeEnd :: RenderLink -> Either String Word32
codeEnd link = maximum . (0 :) <$> sequence
  [(+) <$> hexNumber (C.unpack at) <*> hexNumber (C.unpack size) | [at, size, kind, _] <- map C.words (C.lines (linkSymbols link)), C.unpack kind `elem` ["t", "T"]]

hexNumber :: String -> Either String Word32
hexNumber text = case readHex text of
  [(value, "")] -> Right value
  _ -> Left ("a render symbol row holds " ++ text)

-- | Every function and table of both links outside `resized` holds the same words, but for branches and addresses that follow
-- the unit's own symbols.
sameFunctions :: S.Set String -> Word32 -> (B.ByteString, Symbols) -> (B.ByteString, Symbols) -> Either String ([(String, Word32, Word32)], [(String, Word32)])
sameFunctions functions start (oldBody, old) (newBody, new) = do
  let sizes = [(fst name, size, size') | (name, (_, size)) <- M.toList old, Just (_, size') <- [M.lookup name new], size /= size']
      extra = [(fst name, size) | (name, (_, size)) <- M.toList new, M.notMember name old]
      named allowed names = length names == length allowed && and [any (part `isInfixOf`) names | part <- allowed]
  unless (null [() | name <- M.keys old, M.notMember name new]) $ Left "the new render link drops a symbol"
  unless (named resized [name | (name, _, _) <- sizes]) $ Left ("the new render link resizes " ++ unwords [name | (name, _, _) <- sizes])
  unless (named added (map fst extra)) $ Left ("the new render link adds " ++ unwords (map fst extra))
  sequence_
    [ unless (follows (S.member (fst name) functions) from to) $ Left ("the new render link changes " ++ fst name ++ " at " ++ hex from)
    | (name, (at, size)) <- M.toList old, size /= 0, inside at, Just (at', size') <- [M.lookup name new], size == size'
    , o <- [0, 4 .. size - 4], let from = at + o, let to = at' + o ]
  pure (sizes, extra)
  where
    inside at = at >= start && at < start + fromIntegral (B.length oldBody)
    word body at = wordAt body (at - start)
    follows code from to
      | (from .&. 3, to .&. 3) /= (0, 0) = False
      | code && branch u && branch v = u `shiftR` 24 == v `shiftR` 24 && moved (target from u) (target to v)
      | u == v = True
      | inside u && inside v = moved u v
      | otherwise = u .&. 0xfff0f000 == v .&. 0xfff0f000 && (u `shiftR` 20) `elem` [0xe30, 0xe34] && pairsFollow from to
      where (u, v) = (word oldBody from, word newBody to)
    branch value = value .&. 0x0e000000 == 0x0a000000 && value `shiftR` 28 /= 15
    target at value = at + 8 + (value .&. 0xffffff) * 4 - (if value .&. 0x800000 == 0 then 0 else 0x4000000)
    -- An address in a named symbol moves with it. One in unnamed read-only data only has to stay in the unit.
    moved was is
      | not (inside was) = was == is
      | otherwise = case [at' + was - at | (name, (at, size)) <- M.toList old, was == at || at <= was && was < at + size, Just (at', _) <- [M.lookup name new]] of
          [] -> inside is
          places -> is `elem` places
    pairsFollow from to = case (pairAt oldBody from, pairAt newBody to) of
      (Just was, Just is) -> moved was is
      _ -> False
    -- The address a `movw`, `movt` pair around this word builds.
    pairAt body at = case [ low + high | (l, h) <- [(at, at + 4 * k) | k <- [1 .. 8]] ++ [(at - 4 * k, at) | k <- [1 .. 8]], inside l, inside h
                          , let (x, y) = (word body l, word body h), x `shiftR` 20 == 0xe30, y `shiftR` 20 == 0xe34, x .&. 0xf000 == y .&. 0xf000
                          , let low = immediate x, let high = immediate y `shiftL` 16 ] of
      value : _ -> Just value
      [] -> Nothing
    immediate value = (value `shiftR` 4) .&. 0xf000 + value .&. 0xfff

hex :: Word32 -> String
hex value = "0x" ++ showHex value ""
