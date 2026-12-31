-- | What in an image names an address, and the words that may still name a place where the image puts code over traps.
module Replacement.RootTask.PlaceWords (Row (..), Accepts (..), parseRows, names, places, strays, refusals) where

import Data.Bits (complement, shiftL, shiftR, testBit, (.&.), (.|.))
import qualified Data.ByteString as B
import qualified Data.IntSet as I
import qualified Data.Map.Strict as M
import Data.Maybe (maybeToList)
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.RootTask.InPlace (addressPairs, bothTrap, branchTarget)
import Replacement.RootTask.NandGuards (wordAt)
import Replacement.RootTask.WitnessPlacement (censusImages, trapFill)

data Accepts
  = Anything
  | Only Word32
  | ThumbCode -- ^ Code of ours: its words are instructions, but for the constants that it loads.
  deriving (Eq, Show)

-- | The sites from @rowStart@ to @rowEnd@, exclusive, and why they may name what they name.
data Row = Row {rowStart, rowEnd :: Word32, rowAccepts :: Accepts, rowReason :: String} deriving (Eq, Show)

parseRows :: String -> Either String [Row]
parseRows text = mapM row [(n, line) | (n, line) <- zip [1 :: Int ..] (lines text), take 1 line /= "#", not (null line)]
  where
    row (n, line) = maybe (Left ("line " ++ show n ++ " is no row: " ++ line)) Right $ case columns line of
      [start, end, accepts, reason] | not (null reason) -> do
        parsed <- Row <$> address start <*> address end <*> accepted accepts <*> pure reason
        if rowStart parsed < rowEnd parsed then Just parsed else Nothing
      _ -> Nothing
    accepted column = case column of
      "any" -> Just Anything
      "code" -> Just ThumbCode
      _ -> Only <$> address column
    columns line = case break (== '\t') line of
      (column, _ : rest) -> column : columns rest
      (column, "") -> [column]
    address digits = case digits of
      '0' : 'x' : rest | [(value, "")] <- readHex rest -> Just value
      _ -> Nothing

-- | Every site in `censusImages` and the address it names: words, also by the uncached address, A32 branches and the
-- register pairs of A32. In Thumb code instead the constants it loads and the register pairs of T32.
names :: [Row] -> B.ByteString -> [(Word32, Word32)]
names rows image = concatMap stock censusImages ++ concatMap thumb codes
  where
    codes = [(rowStart row, rowEnd row) | row <- rows, rowAccepts row == ThumbCode]
    inCode at = any (\(from, to) -> at >= from && at < to) codes
    cached word = word .&. complement 0x40000000
    stock (base, size) =
      [ (at, named) | at <- [base, base + 4 .. base + size - 4], not (inCode at), let word = wordAt image at
      , named <- cached word : maybeToList (branchTarget at word) ++ take 1 (addressPairs image base at word), named .&. 3 == 0 ]
    thumb (from, to) =
      [ (at, cached (wordAt image at)) | at <- map fromIntegral (I.toAscList (I.fromList (loaded from to))), wordAt image at .&. 3 == 0 ]
      ++ [ (at, named) | at <- [from, from + 2 .. to - 4], named <- take 1 (thumbPair image from at), named .&. 3 == 0 ]
    loaded from to =
      [ fromIntegral target | at <- [from, from + 2 .. to - 4], target <- maybeToList (literal image at), target .&. 3 == 0, target >= from, target + 4 <= to ]

halfAt :: B.ByteString -> Word32 -> Word32
halfAt image at = (if testBit at 1 then (`shiftR` 16) else id) (wordAt image (at .&. complement 3)) .&. 0xffff

-- | Where the `ldr` at this address takes its constant from.
literal :: B.ByteString -> Word32 -> Maybe Word32
literal image at
  | half .&. 0xf800 == 0x4800 = Just (base + 4 * (half .&. 0xff))
  | half == 0xf8df = Just (base + offset)
  | half == 0xf85f = Just (base - offset)
  | otherwise = Nothing
  where
    half = halfAt image at
    base = (at + 4) .&. complement 3
    offset = halfAt image (at + 2) .&. 0xfff

-- | The address that the `movt` here completes with a `movw` of the same register shortly before it.
thumbPair :: B.ByteString -> Word32 -> Word32 -> [Word32]
thumbPair image from at
  | first at .&. 0xfbf0 /= 0xf2c0 || testBit (second at) 15 = []
  | otherwise =
      [ immediate at `shiftL` 16 .|. immediate low | back <- [2 .. 16], at >= from + 2 * back, let low = at - 2 * back
      , first low .&. 0xfbf0 == 0xf240, not (testBit (second low) 15), register low == register at ]
  where
    first = halfAt image
    second a = halfAt image (a + 2)
    register a = second a .&. 0xf00
    immediate a = (first a .&. 0xf) `shiftL` 12 .|. (first a .&. 0x400) `shiftL` 1 .|. (second a .&. 0x7000) `shiftR` 4 .|. second a .&. 0xff

-- | The runs of words that are traps in @parent@ and not in @image@.
places :: B.ByteString -> B.ByteString -> [(Word32, Word32)]
places parent image = foldr joined [] [at | (base, size) <- censusImages, at <- [base, base + 4 .. base + size - 4], isTrap (wordAt parent at), not (isTrap (wordAt image at))]
  where
    isTrap word = word == bothTrap || word == trapFill
    joined at ((from, to) : rest) | at + 4 == from = (at, to) : rest
    joined at rest = (at, at + 4) : rest

-- | What @image@ has from @parent@ and names a place: site and address. The words an image changes itself are how its code
-- is entered.
strays :: [Row] -> B.ByteString -> B.ByteString -> [(Word32, Word32)]
strays rows parent image = case places parent image of
  [] -> []
  taken@((lowest, _) : _) ->
    let byStart = M.fromAscList taken
        isTaken a = a >= lowest && maybe False ((a <) . snd) (M.lookupLE a byStart)
    in [found | found@(at, named) <- names rows image, isTaken named, kept at]
  where
    kept at = let word = at .&. complement 3 in wordAt parent word == wordAt image word

refusals :: [Row] -> B.ByteString -> B.ByteString -> [String]
refusals rows parent image =
  [ hex at ++ " names " ++ hex named ++ ", where the image puts code over a trap; not in place-words.tsv"
  | (at, named) <- strays rows parent image, not (any (accepts at named) rows) ]
  where
    accepts at named row = at >= rowStart row && at < rowEnd row && rowAccepts row `elem` [Anything, Only named]
    hex value = "0x" ++ showHex value ""
