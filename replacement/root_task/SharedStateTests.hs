module Main (main) where

import Control.Monad (forM_, unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.Word (Word32)
import Replacement.RootTask.SharedState
import System.Exit (exitFailure)

image :: [Word32] -> B.ByteString
image = B.pack . concatMap (\w -> [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]])

-- | A unit at 0x1000 whose function stores a halfword at 0x1600000 + `offset` in a register, and code at 0x3000 that calls
-- the reader of 0x1600090.
stock :: Word32 -> Code
stock offset = code
  [ (0x1000, image [0xe92d4010, 0xe3004000, 0xe3404160, 0xe3a03000 + offset, 0xe18400b3, 0xe8bd8010])
  , (0x3000, image [0xe92d4000, 0xeb000000, 0xe8bd8000, 0xe92d4010, 0xe3004000, 0xe3404160, 0xe1d409b0, 0xe8bd8010]) ] []

unit :: Boundary
unit = Boundary [(0x1000, 0x2000)] (Entries []) []

names :: [Word32] -> Named
names values = named (image values) ""

-- | As `stock`, with the unit's function given as its words.
storing :: [Word32] -> Code
storing words' = code
  [ (0x1000, image words')
  , (0x3000, image [0xe92d4000, 0xeb000000, 0xe8bd8000, 0xe92d4010, 0xe3004000, 0xe3404160, 0xe1d409b0, 0xe8bd8010]) ] []

main :: IO ()
main = do
  let (shared, _) = sharedWords (stock 0x90) unit (names [])
      wordsOf words' = map sharedAt (fst (sharedWords (storing words') unit (names [])))
      lostIn words' = [form u | u <- snd (sharedWords (storing words') unit (names [])), side u == Retired]
      base = [0xe92d4010, 0xe3004000, 0xe3404160]
      return' = [0xe8bd8010]
      rule text = either error id (parseRulings ("from\tto\tkind\truling\treason\n" ++ text))
      problems rulings held = length (violations (rule rulings) (names held) shared)
      maintained = "0x1600090\t0x1600090\tA\tmaintained\ttest\n"
      cases =
        [ ("a retired store with its offset in a register is shared with a live load", shared == [Shared 0x1600090 RetiredToLive False [0x1000] [0x300c]])
        , ("a store elsewhere is not shared", null (fst (sharedWords (stock 0x40) unit (names []))))
        , ("a store in a second range of the unit is shared", map sharedAt (fst (sharedWords (stock 0x90) (Boundary [(0x4000, 0x5000), (0x1000, 0x2000)] (Entries []) []) (names []))) == [0x1600090])
        , ("a function outside every range is not retired", null (fst (sharedWords (stock 0x90) (Boundary [(0x4000, 0x5000)] (Entries []) []) (names []))))
        , ("under a link in the unit, a function it names is retired", map sharedAt (fst (sharedWords (stock 0x90) unit { replaced = Whole } (names [0x1000]))) == [0x1600090])
        , ("a store through the uncached alias is shared", map sharedAt (fst (sharedWords (storing [0xe92d4010, 0xe3004000, 0xe3444160, 0xe3a03090, 0xe18400b3, 0xe8bd8010]) unit { replaced = Whole } (names []))) == [0x1600090])
        , ("a word only the link and live code use is claimed", map sharing (fst (sharedWords (stock 0x40) unit { replaced = Whole } (names [0x41600090]))) == [Claimed])
        , ("a function the replacement calls is not retired", null (fst (sharedWords (stock 0x90) unit (names [0x1000]))))
        , ("an address added from a register is followed", wordsOf (base ++ [0xe3a03090, 0xe0844003, 0xe1c400b0] ++ return') == [0x1600090])
        , ("a loop's first element is the start of a block", map startsBlock (fst (sharedWords (storing (base ++ [0xe2844090, 0xe0c400b2, 0xe2511001, 0x1afffffc] ++ return')) unit (names []))) == [True])
        , ("an address from a callee is reported", CalleeResult `elem` lostIn [0xe92d4010, 0xebfffbfd, 0xe5801000, 0xe8bd8010])
        , ("an address from a product is reported", OtherArithmetic `elem` lostIn [0xe92d4010, 0xe0040291, 0xe5841000, 0xe8bd8010])
        , ("a shared word needs a ruling", problems "" [0x1600090] == 1)
        , ("a maintained word the image names passes", problems maintained [0x1600090] == 0)
        , ("a maintained word the image does not name is refused", problems maintained [0x1600000] >= 1)
        , ("a word of the other direction is not covered", problems "0x1600090\t0x1600090\tB\tread in place\ttest\n" [0x1600090] == 1)
        , ("a ruling on no shared word is refused", problems (maintained ++ "0x1700000\t0x1700000\tA\tnot needed\ttest\n") [0x1600090] == 1) ]
      failed = [name | (name, False) <- cases]
  forM_ failed (putStrLn . ("FAILED: " ++))
  unless (null failed) exitFailure
