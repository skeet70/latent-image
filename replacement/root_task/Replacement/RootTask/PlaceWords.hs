-- | The words that may still name a place where an image puts code over traps.
module Replacement.RootTask.PlaceWords (Row (..), Sites (..), Accepts (..), parseRows, places, strays, refusals) where

import Data.Bits (complement, (.&.))
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.RootTask.AddressNames (How (..), Link, Name (..), addressNames)
import Replacement.RootTask.InPlace (bothTrap)
import Replacement.RootTask.NandGuards (wordAt)
import Replacement.RootTask.WitnessPlacement (censusImages, trapFill)

data Accepts = Anything | Only Word32 deriving (Eq, Show)

data Sites
  = Between Word32 Word32 -- ^ The second is exclusive.
  | Linked -- ^ Any site of an owned link.
  deriving (Eq, Show)

-- | Where something may name a place, what it may name, and why.
data Row = Row {rowSites :: Sites, rowAccepts :: Accepts, rowReason :: String} deriving (Eq, Show)

parseRows :: String -> Either String [Row]
parseRows text = mapM row [(n, line) | (n, line) <- zip [1 :: Int ..] (lines text), take 1 line /= "#", not (null line)]
  where
    row (n, line) = maybe (Left ("line " ++ show n ++ " is no row: " ++ line)) Right $ case columns line of
      [start, end, accepts, reason] | not (null reason) -> Row <$> sites start end <*> accepted accepts <*> pure reason
      _ -> Nothing
    sites "linked" "linked" = Just Linked
    sites start end = do
      from <- address start
      to <- address end
      if from < to then Just (Between from to) else Nothing
    accepted column = if column == "any" then Just Anything else Only <$> address column
    columns line = case break (== '\t') line of
      (column, _ : rest) -> column : columns rest
      (column, "") -> [column]
    address digits = case digits of
      '0' : 'x' : rest | [(value, "")] <- readHex rest -> Just value
      _ -> Nothing

-- | The runs of words that are traps in @parent@ and not in @image@.
places :: B.ByteString -> B.ByteString -> [(Word32, Word32)]
places parent image = foldr joined [] [at | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], isTrap (wordAt parent at), not (isTrap (wordAt image at))]
  where
    isTrap word = word == bothTrap || word == trapFill
    joined at ((from, to) : rest) | at + 4 == from = (at, to) : rest
    joined at rest = (at, at + 4) : rest

-- | What @image@ has from @parent@ and names a place, also by its uncached address: `nameOf` is the cached one. The words an
-- image changes itself are how its code is entered.
strays :: [Link] -> B.ByteString -> B.ByteString -> [Name]
strays links parent image = case places parent image of
  [] -> []
  taken@((lowest, _) : _) ->
    let byStart = M.fromAscList taken
        isTaken a = a .&. 3 == 0 && a >= lowest && maybe False ((a <) . snd) (M.lookupLE a byStart)
    in [name {nameOf = named} | name <- addressNames links image, nameHow name /= EarlierPair, let named = cached name, isTaken named, kept (nameAt name)]
  where
    cached name = if nameHow name == Jump then nameOf name else nameOf name .&. complement 0x40000000
    kept at = let word = at .&. complement 3 in wordAt parent word == wordAt image word

refusals :: [Row] -> [Link] -> B.ByteString -> B.ByteString -> [String]
refusals rows links parent image =
  [ hex (nameAt name) ++ " names " ++ hex (nameOf name) ++ ", where the image puts code over a trap; not in place-words.tsv"
      ++ (if nameLinked name then "" else ", and no link in links/ beside the parent says what it is")
  | name <- strays links parent image, not (any (accepts name) rows) ]
  where
    accepts name row = at (rowSites row) name && rowAccepts row `elem` [Anything, Only (nameOf name)]
    at (Between from to) name = nameAt name >= from && nameAt name < to
    at Linked name = nameLinked name
    hex value = "0x" ++ showHex value ""
