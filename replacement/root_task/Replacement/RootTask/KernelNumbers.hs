-- | The numbers of kernel tasks and queues, `replacement/kernel-numbers.tsv`, and the refusal of an image whose own code
-- creates one under a number that is taken.
module Replacement.RootTask.KernelNumbers
  ( Number, Owner (..), Row (..), parseRows, clashes
  , Object (..), Creation (..), creations, changesBetween, refusals
  ) where

import qualified A32
import Data.Bits (shiftR, (.&.), (.|.), shiftL)
import qualified Data.ByteString as B
import Data.List (find)
import Data.Maybe (isJust, isNothing, listToMaybe, mapMaybe)
import qualified Data.Set as S
import Data.Word (Word32)
import Numeric (readHex, showHex)
import Replacement.RootTask.NandGuards (Change (..), wordAt)

type Number = Word32

-- | A stock row names its creator. A row of ours names the stage report it belongs to and the stock creator it replaces.
data Owner = Stock Word32 | Ours String (Maybe Word32) deriving (Eq, Show)

data Row = Row { number :: Number, name :: String, owner :: Owner } deriving (Eq, Show)

parseRows :: String -> Either String [Row]
parseRows text = mapM row [(n, line) | (n, line) <- zip [1 :: Int ..] (lines text), take 1 line /= "#", not (null line)]
  where
    row (n, line) = maybe (Left ("line " ++ show n ++ " is no row: " ++ line)) Right $ case columns line of
      [number', name', priority, stack, owner', creator] -> do
        _ <- decimal priority
        _ <- address stack
        Row <$> decimal number' <*> pure name' <*> case owner' of
          "stock" -> Stock <$> address creator
          _ -> Ours owner' <$> if creator == "-" then Just Nothing else Just <$> address creator
      _ -> Nothing
    columns line = case break (== '\t') line of
      (column, _ : rest) -> column : columns rest
      (column, "") -> [column]
    decimal, address :: String -> Maybe Word32
    decimal digits = case reads digits of
      [(value, "")] -> Just (fromInteger value)
      _ -> Nothing
    address digits = case digits of
      '0' : 'x' : rest | [(value, "")] <- readHex rest -> Just value
      _ -> Nothing

-- | Rows of ours whose number another row holds, unless they replace that row's creator. Two reports of one unit may
-- share a number.
clashes :: [Row] -> [String]
clashes rows =
  [ show (number row) ++ " of " ++ report ++ " is " ++ name other ++ "'s"
  | row@(Row _ _ (Ours report replaces)) <- rows, other <- rows, other /= row, number other == number row
  , case owner other of
      Stock creator -> replaces /= Just creator
      Ours _ _ -> name other /= name row ]

data Object = Task | Queue | Allocated deriving (Eq, Show)

-- | A call of stock's creator in code an image adds, and the number it passes where the words before it say.
data Creation = Creation { site :: Word32, object :: Object, passes :: Maybe Number } deriving (Eq, Show)

creators :: [(Word32, Object)]
creators = [(0x725dd8, Task), (0x724cdc, Queue), (0x728804, Allocated)]

-- | The creations among the words an image changes: a branch to a creator, or its address in a literal or a register.
creations :: B.ByteString -> [Change] -> [Creation]
creations image changes = mapMaybe creation (S.toAscList changed)
  where
    changed = S.fromList (map changeAddress changes)
    at = wordAt image
    creation a = do
      object' <- lookup (reached a) creators
      pure (Creation a object' (if at a `elem` map fst creators then Nothing else numberBefore object' a))
    reached a
      | at a .&. 0x0e000000 == 0x0a000000, Just target <- A32.directTarget a (at a) = target
      | Just (register, low) <- moveLow (at a)
      , Just high <- listToMaybe [h | step <- [4, 8 .. 16], S.member (a + step) changed, Just (r, h) <- [moveHigh (at (a + step))], r == register] = high `shiftL` 16 .|. low
      | otherwise = at a
    numberBefore object' a = do
      argument <- argumentAt =<< find (\word -> isJust (argumentAt word) || sets (at word)) (map (a -) [4, 8 .. 48])
      value <- case object' of
        Queue -> Just argument
        Allocated -> Nothing
        Task | fromIntegral argument + 4 <= B.length image, argument .&. 3 == 0 -> Just (at argument)
             | otherwise -> Nothing
      if value >= 1 && value <= 120 then Just value else Nothing
    -- A load or a data instruction that writes r0, but for the upper half of a constant.
    sets w = w .&. 0x0000f000 == 0 && (w .&. 0x0c100000 == 0x04100000 || w .&. 0x0c000000 == 0 && w .&. 0x01900000 /= 0x01100000 && w .&. 0x0ff00000 /= 0x03400000)
    -- What an instruction puts into r0, if it is a constant.
    argumentAt a
      | at a .&. 0xfffff000 == 0xe59f0000 = Just (at (a + 8 + at a .&. 0xfff))
      | at a .&. 0xffffff00 == 0xe3a00000 = Just (at a .&. 0xff)
      | Just (0, low) <- moveLow (at a) = Just (maybe low (\high -> high `shiftL` 16 .|. low) (listToMaybe [h | Just (0, h) <- [moveHigh (at (a + 4))]]))
      | otherwise = Nothing
    moveLow = move 0xe3000000
    moveHigh = move 0xe3400000
    move kind w = if w .&. 0xfff00000 == kind then Just (w `shiftR` 12 .&. 15, w `shiftR` 4 .&. 0xf000 .|. w .&. 0xfff) else Nothing

-- | The words that differ, past the header sector.
changesBetween :: B.ByteString -> B.ByteString -> [Change]
changesBetween parent image =
  [ Change at (wordAt parent at) (wordAt image at)
  | at <- [0x200, 0x204 .. fromIntegral (min (B.length parent) (B.length image)) - 4], wordAt parent at /= wordAt image at ]

-- | Why the image that the report describes may not be staged.
refusals :: [Row] -> String -> [Creation] -> [String]
refusals rows report found =
  clashes rows ++
  [ "0x" ++ showHex (site creation) " creates a " ++ show (object creation) ++ ", and kernel-numbers.tsv has no row for " ++ report | null ours, creation <- found ] ++
  [ "0x" ++ showHex (site creation) (" creates " ++ show n ++ maybe "" (\row -> ", which is " ++ name row ++ "'s") (find ((== n) . number) rows) ++ ", not the number of its row")
  | not (null ours), creation <- found, Just n <- [passes creation], n `notElem` map number ours ] ++
  [ "no call shows which number " ++ report ++ " creates" | not (null ours), all replacesNone ours, not (null found), all (isNothing . passes) found ]
  where
    ours = [row | row@(Row _ _ (Ours report' _)) <- rows, report' == report]
    replacesNone row = case owner row of
      Ours _ (Just _) -> False
      _ -> True
