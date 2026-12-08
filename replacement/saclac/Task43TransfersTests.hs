module Main (main) where

import Control.Monad (unless)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.Saclac.Task43Transfers
import System.Exit (exitFailure)

code :: [Word32] -> Code
code = codeFrom 0 . zip [0, 4 ..]

noLiterals :: Link
noLiterals = isolated (const Nothing)

-- | `caller` at 0x0 passes 0x40 in r0 to `callee` at 0x100, which enters r0 through r12.
caller, callee :: Code
caller = code [0xe3a00040, 0xeb00003d]
callee = codeFrom 0x100 (zip [0x100, 0x104] [0xe1a0c000, 0xe12fff1c])

linked :: Maybe [Word32] -> Link
linked calls = Link (const Nothing) (\address -> Just (if address < 0x100 then caller else callee)) (\start -> if start == 0x100 then calls else Just []) (const Nothing)

check :: String -> Bool -> IO Bool
check name passed = do
  unless passed (putStrLn ("FAIL " ++ name))
  pure passed

main :: IO ()
main = do
  results <- sequence
    [ check "a loop that changes the transfer register leaves the site untraceable" $
        produce noLiterals (code [0xe3a04a01, 0xe2844010, 0xe3550000, 0x1afffffc, 0xe12fff14]) 0x10 4 == Nothing
    , check "a loop that leaves the transfer register unchanged keeps its value" $
        produce noLiterals (code [0xe3a04a01, 0xe2855001, 0xe3550000, 0x1afffffc, 0xe12fff14]) 0x10 4 == Just [Produced 0x1000 Nothing Nothing]
    , check "a flag-setting conditional write is split on the flags before it" $
        maybe False (elem 0x100 . map producedValue)
          (produce noLiterals (code [0xe3a01001, 0xe3500000, 0x12511001, 0x02811c01, 0xe12fff11]) 0x10 1)
    , check "a data-processing write to PC and a PC-relative PC load are computed branches; returns are not" $
        computedBranches (code [0xe08ff100, 0xe79ff100, 0xe8bd8010, 0xe12fff1e]) == [0x0, 0x4]
    , check "a join from which the code does not run straight to the site is refused" $
        either ("does not run straight to the site" `isInfixOf`) (const False)
          (joinPoint (code [0xe3500000, 0x0a000001, 0xe3a01001, 0xe3a01002, 0xe12fff1e, 0xe12fff11]) 0x14)
    , check "a join where two paths meet at the site is the site" $
        joinPoint (code [0xe3500000, 0x0a000001, 0xe3a01001, 0xe3a01002, 0xe12fff1e, 0xe12fff11]) 0x10 == Right 0x10
    , check "an argument register at the entry takes the value each direct caller passes" $
        produce (linked (Just [0x4])) callee 0x104 12 == Just [Produced 0x40 Nothing Nothing]
    , check "an argument of a function whose address the link holds is untraceable" $
        produce (linked Nothing) callee 0x104 12 == Nothing
    , check "an argument of a function with no direct caller is untraceable" $
        produce (linked (Just [])) callee 0x104 12 == Nothing
    , check "a register-indexed load from a linked table holds every word of the table" $
        produce (Link (\a -> if a == 0xc then Just 0x200 else Nothing) (const Nothing) (const Nothing) (\a -> if a == 0x200 then Just [0xa, 0xb] else Nothing))
          (code [0xe59f1004, 0xe7912100, 0xe12fff12]) 0x8 2
          == Just [Produced 0xa Nothing (Just 0x200), Produced 0xb Nothing (Just 0x200)]
    , check "a register-indexed load from an address that starts no linked table is untraceable" $
        produce (Link (\a -> if a == 0xc then Just 0x204 else Nothing) (const Nothing) (const Nothing) (\a -> if a == 0x200 then Just [0xa, 0xb] else Nothing))
          (code [0xe59f1004, 0xe7912100, 0xe12fff12]) 0x8 2 == Nothing
    ]
  unless (and results) exitFailure
