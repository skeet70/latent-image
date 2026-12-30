module Main (main) where

import qualified ArmElf as ELF
import Control.Monad (unless)
import Data.Bits (shiftR, (.&.), (.|.))
import Data.Either (isLeft)
import qualified Data.ByteString as B
import qualified Data.Map.Strict as M
import Data.Word (Word32)
import StockStack
import System.Exit (exitFailure)
import VfpCensus

base :: Word32
base = 0x10000

at :: Int -> Word32
at index = base + 4 * fromIntegral index

bl :: Int -> Int -> Word32
bl from to = 0xeb000000 .|. (((at to - (at from + 8)) `shiftR` 2) .&. 0x00ffffff)

main :: IO ()
main = do
  let floating =
        [ ("vpush {d8}", 0xed2d8b02), ("vpop {d8}", 0xecbd8b02), ("vmrs r4, fpexc", 0xeef84a10), ("vmsr fpexc, r4", 0xeee84a10)
        , ("vldr s15, [r11, #-0x64]", 0xed5b7a19), ("vldrne s17", 0x1d5b8a3d), ("vmov d7, r1, r0", 0xec410b17)
        , ("vmov s15, r6", 0xee076a90), ("vadd.i32 d0, d0, d0", 0xf2200800), ("vld1.32 {d0}, [r0]", 0xf420078f) ]
      other =
        [ ("svc #0", 0xef000000), ("mcr p15, 0, r2, c13, c0, 2", 0xee0d2f50), ("mrc p14, 0, r0, c0, c5, 0", 0xee100e15)
        , ("udf", 0xe7f000f0), ("pld [r0]", 0xf5d0f000), ("bl", 0xeb000010), ("push {r4, lr}", 0xe92d4010) ]
      image symbols = ELF.Elf 0 [] [] symbols B.empty
      placed = ELF.InSection 1
      arm = ELF.Symbol "$a" base 0 ELF.OtherSymbol placed
      thumb =
        [ ("a $t mapping symbol", [arm, ELF.Symbol "$t" (at 4) 0 ELF.OtherSymbol placed])
        , ("a numbered $t mapping symbol", [arm, ELF.Symbol "$t.1" (at 4) 0 ELF.OtherSymbol placed])
        , ("a function with bit 0 set", [arm, ELF.Symbol "f" (at 4 .|. 1) 4 ELF.FunctionSymbol placed]) ]
      -- An 8-byte ARM body, then Thumb halfwords, in one executable section.
      declared halves = ELF.Elf 0 [ELF.Section ".text" 1 6 base 0 16] [] [arm, ELF.Symbol "$t" (at 2) 0 ELF.OtherSymbol placed]
        (B.concat ([B.pack [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]] | w <- [0xe92d4010, 0xe8bd8010 :: Word32]]
          ++ [B.pack [fromIntegral h, fromIntegral (h `shiftR` 8)] | h <- halves :: [Word32]]))
      -- root: push {r4, lr}; bl 3; pop {r4, pc}; 3: vpush {d8}; vpop {d8}; bx lr
      program = [0xe92d4010, bl 1 3, 0xe8bd8010, 0xed2d8b02, 0xecbd8b02, 0xe12fff1e]
      code = stockCode [(base, B.concat [B.pack [fromIntegral (w `shiftR` s) | s <- [0, 8, 16, 24]] | w <- program])] []
      walk = stockDepth code (Supplied M.empty) (IndirectTargets 0x96bd20 M.empty M.empty [] (const Nothing) [] False) noSwitches
      results = [("root", base, walk base), ("tail", at 5, walk (at 5))]
      cases =
        [(name ++ " is a floating-point word", floatingWord word) | (name, word) <- floating]
        ++ [(name ++ " is not a floating-point word", not (floatingWord word)) | (name, word) <- other]
        ++ [ ( "a root whose callee pushes d8 reports both VFP words with the callee innermost, the gate lists its call site, and the unit counts them reached"
             , censusLines code walk (Census [Unit "callee" (at 3) (at 6)] [at 3]) results ==
                 [ "vfp_root root 0x10000 visited=6 hits=2 supplied="
                 , "vfp_root tail 0x10014 visited=1 hits=0 supplied="
                 , "vfp_hit root 0x1000c 0xed2d8b02 unit=callee chain= 0x10000 0x1000c"
                 , "vfp_hit root 0x10010 0xecbd8b02 unit=callee chain= 0x10000 0x1000c"
                 , "vfp_gate root 0x1000c 0x10004"
                 , "vfp_unit callee 0x1000c 0x10018 words=2 reachable=2" ] ) ]
        ++ [ (name ++ " is refused", isLeft (refuseThumb (image symbols))) | (name, symbols) <- thumb ]
        ++ [ ("an ARM image is admitted", refuseThumb (image [arm]) == Right ()) ]
        ++ [ (name, isLeft (admitThumb start (at 4) (declared halves)) == refused)
           | (name, start, halves, refused) <-
               [ ("a declared Thumb body is admitted", at 2, [0xfbb3, 0xf3fc, 0xbf07, 0x4770], False)
               , ("Thumb code before the declared extent is refused", at 3, [0xfbb3, 0xf3fc, 0xbf07, 0x4770], True)
               , ("a vldr in declared Thumb code is refused", at 2, [0xed90, 0x0a00, 0xbf07, 0x4770], True)
               , ("a vld1 in declared Thumb code is refused", at 2, [0xf960, 0x078f, 0xbf07, 0x4770], True) ] ]
        ++ [ ("an extent that does not end its section is refused", isLeft (admitThumb (at 2) (at 3) (declared [0x4770, 0x4770, 0x4770, 0x4770]))) ]
      failures = [name | (name, False) <- cases]
  mapM_ (putStrLn . ("FAIL " ++)) failures
  unless (null failures) exitFailure
  putStrLn ("vfp census: " ++ show (length cases) ++ " cases passed")
