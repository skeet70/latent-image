module Main (main) where

import qualified ArmElf as E
import Control.Monad (forM_, unless)
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import Data.List (sort)
import Data.Word (Word32)
import Replacement.RootTask.AddressNames

check :: String -> Bool -> IO ()
check name ok = unless ok (ioError (userError name))

code :: [Word32] -> B.ByteString
code words' = B.pack [fromIntegral (word `shiftR` s) | word <- words', s <- [0, 8, 16, 24]]

-- | Zeros with the given words at an address.
image :: Word32 -> [Word32] -> B.ByteString
image at words' = B.concat [B.replicate (fromIntegral at) 0, code words', B.replicate (0x1460000 - fromIntegral at - 4 * length words') 0]

-- | A link of one section with its mapping symbols.
link :: Bool -> Word32 -> [(String, Word32)] -> [Word32] -> Link
link executable at marks words' = readLink E.Elf
  { E.elfEntry = at
  , E.elfSections = [E.Section "s" 1 (if executable then 6 else 2) at 0 (4 * fromIntegral (length words'))]
  , E.elfSegments = []
  , E.elfSymbols = [E.Symbol mark place 0 E.OtherSymbol (E.InSection 0) | (mark, place) <- marks]
  , E.elfBytes = code words' }

-- | What the words of a link name, but for zero.
namesOf :: Bool -> Word32 -> [(String, Word32)] -> [Word32] -> [(Word32, Word32, How)]
namesOf executable at marks words' = found [link executable at marks words'] at words'

found :: [Link] -> Word32 -> [Word32] -> [(Word32, Word32, How)]
found links at words' = sort [(nameAt name, nameOf name, nameHow name) | name <- addressNames links (image at words'), nameOf name /= 0]

thumb, arm :: Word32 -> [Word32] -> [(Word32, Word32, How)]
thumb at = namesOf True at [("$t", at)]
arm at = namesOf True at [("$a.7", at)]

main :: IO ()
main = do
  -- Words of owned images that read as an address or as a branch into another unit.
  forM_ [ (0xba5f80, [0xe8990081, 0xeb08003e, 0x30b40080], 0xba5f84, 0xda6084), (0xb8d9a0, [0x45eb05, 0x689060, 0x955e2600], 0xb8d9a4, 0x689060)
        , (0xba0c34, [0xe0e07057, 0x68f648, 0xf648e0dd], 0xba0c38, 0x68f648), (0xb6e90c, [0x90a0f8df, 0x6ce890, 0xc16c2000], 0xb6e910, 0x6ce890)
        , (0xb897b4, [0x46494658, 0x6ce890, 0x464ac16c], 0xb897b8, 0x6ce890), (0xbb1784, [0x6ce894, 0x120f10b], 0xbb1784, 0x6ce894)
        , (0xbcb8e8, [0x878f10d, 0x6ce890, 0x1bb0f642], 0xbcb8ec, 0x6ce890) ] $ \(at, words', site, named) -> do
    check "words without a link do not show the case" ((site, named) `elem` [(a, n) | (a, n, _) <- found [] at words'])
    check "an instruction of Thumb code is an address" (site `notElem` [a | (a, _, _) <- thumb at words'])
  check "an A32 instruction is an address" (arm 0xf3642c [0xe1921001, 0x675890, 0xe3a01000] == [])
  check "a number in data is a branch" (namesOf False 0x1388e40 [] [1, 0xbcc0503] == [(0x1388e40, 1, Constant), (0x1388e44, 0xbcc0503, Constant)])

  -- ldr r0, [pc, #0]; bx lr; the constant
  check "a constant behind code is missed" (namesOf True 0xb40000 [("$t", 0xb40000), ("$d", 0xb40004)] [0x47704800, 0x68f648] == [(0xb40004, 0x68f648, Constant)])
  check "an address in data is missed" (namesOf False 0xb40000 [] [0x757534] == [(0xb40000, 0x757534, Constant)])
  -- nop; bl 0x725a04, which begins in the middle of a word
  check "a Thumb call is missed" (thumb 0xb40000 [0xf7e5bf00, 0xbf00f4ff] == [(0xb40002, 0x725a04, Jump)])
  -- movw r1, #0xf648; movt r1, #0x68
  check "a Thumb pair is missed" (thumb 0xb40000 [0x6148f24f, 0x0168f2c0] == [(0xb40004, 0x68f648, Pair)])
  -- movs r1, #8; movt r1, #0x68; nop
  check "a Thumb pair with a short move is missed" (thumb 0xb40000 [0xf2c02108, 0xbf000168] == [(0xb40002, 0x680008, Pair)])
  check "an A32 pair is missed" (arm 0xb40000 [0xe30f1648, 0xe3401068] == [(0xb40004, 0x68f648, Pair)])
  check "an A32 call is missed" (arm 0xb40000 [0xeb08003e] == [(0xb40000, 0xd40100, Jump)])

  -- blx 0xd40102
  check "an A32 call into Thumb code is missed" (arm 0xb40000 [0xfb08003e] == [(0xb40000, 0xd40102, Jump)])

  let owned = [0x45eb05, 0x689060, 0x955e2600]
      ours = link True 0xb8d9a0 [("$t", 0xb8d9a0)] owned
      changed = [0x45eb05, 0x689064, 0x955e2600]
  check "a word that the image changed is read as the link has it" ((0xb8d9a4, 0x689064, Constant) `elem` found [ours] 0xb8d9a0 changed)
  check "a word beside a changed one is not the link's" ((0xb8d9a0, 0x45eb05, Constant) `notElem` found [ours] 0xb8d9a0 changed)
  check "code before the first mapping symbol is taken for the link's" ((0xb8d9a0, 0x689060, Constant) `elem` namesOf True 0xb8d9a0 [("$t", 0xb8d9a4)] [0x689060, 0])
  check "a link of another image counts as held" (map (\words' -> mostlyHeld (image 0xb8d9a0 words') ours) [owned, changed, [1, 2, 3]] == [True, True, False])
