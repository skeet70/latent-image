{-# LANGUAGE OverloadedStrings #-}
-- | What `parseTable` refuses and `checkImage` reports, on the committed table changed in one place and a small image.
module Main (main) where

import Control.Monad (unless)
import Data.Aeson (Value, eitherDecodeStrict')
import Data.Bits (shiftR)
import qualified Data.ByteString as B
import qualified Data.ByteString.Char8 as BC
import Data.Either (isLeft, isRight)
import Data.List (isInfixOf)
import Data.Word (Word32)
import Replacement.ModalRuntime.MenuTables (image4)
import SettingsTable
import System.Environment (getArgs)

expect :: String -> Bool -> IO ()
expect name ok = unless ok (fail name)

table :: String -> B.ByteString
table row = BC.pack ("{\"schema\": 1, \"settings\": [" ++ row ++ "]}")

-- | A film setting with two choices and the changed parts.
film :: String -> String -> String -> String
film bits codes def = "{\"name\": \"film\", \"property\": \"0xfe\", \"field\": {\"byte\": 138, \"lsb\": 4, \"bits\": " ++ bits
  ++ "}, \"custom_record\": true, \"default\": " ++ def ++ ", \"menu\": \"0xfe\", \"node\": \"0x81c000\", \"codes\": " ++ codes
  ++ ", \"screen\": \"UI1\", \"companions\": []}"

good :: String
good = "{\"provia\": {\"row\": 0, \"code\": 0}, \"mono\": {\"row\": 1, \"code\": 11}}"

-- | Image 4 with the film's conversion table and a menu node that offers ROWS.
image :: [Word32] -> B.ByteString
image rows = foldl place (B.replicate (0x81d000 - 0x61c400) 0)
  [ (0x81b09c + 4 * 0xfe, [0x81c100])
  , (0x81c100, [0, 0, 0, 11, 0, 4, 2, 0, 2, 0xffff, 0xffff, 0xffff])
  , (0x81c000 + 32, [0x81c200])
  , (0x81c200, concat [[row, 0] | row <- rows] ++ [0x7ffffffe, 0]) ]
  where
    place bytes (at, values) = let start = at - 0x61c400; new = B.concat (map le values) in B.concat [B.take start bytes, new, B.drop (start + B.length new) bytes]
    le value = B.pack [fromIntegral (value `shiftR` (8 * i)) | i <- [0 .. 3]]

-- | The film's getter: field and default of the ordinary slot, and a field of C's record.
manifest :: String -> String -> Either String Value
manifest offset def = eitherDecodeStrict' (BC.pack ("{\"properties\": [{\"property\": \"0xfe\", \"getter\": {\"paths\": ["
  ++ path True False (field offset) ++ "," ++ path True True ("{\"kind\": \"constant\", \"value\": \"" ++ def ++ "\"}") ++ "," ++ path False False (field "356") ++ "]}}]}"))
  where
    field at = "{\"kind\": \"field\", \"location\": {\"offset\": " ++ at ++ "}, \"extract\": {\"lsb\": 4, \"bits\": 4}}"
    path ordinary isDefault result = "{\"end\": {\"result\": " ++ result ++ "}, \"guards\": [" ++ guard' "3" ordinary ++ "," ++ guard' "2" isDefault ++ "]}"
    guard' argument holds = "{\"subject\": {\"argument\": " ++ argument ++ "}, \"condition\": \"eq\", \"constant\": \"0x1\", \"holds\": " ++ (if holds then "true" else "false") ++ "}"

main :: IO ()
main = do
  [committed] <- getArgs
  expect "the committed table is refused" . isRight . parseTable =<< B.readFile committed
  let parsed bits codes def = parseTable (table (film bits codes def))
  expect "a good row is refused" (isRight (parsed "4" good "0"))
  expect "a code outside the field is accepted" (isLeft (parsed "3" good "0"))
  expect "a default that is not allowed is accepted" (isLeft (parsed "4" good "3"))
  expect "two names for one code are accepted" (isLeft (parsed "4" "{\"a\": {\"row\": 0, \"code\": 0}, \"b\": {\"row\": 1, \"code\": 0}}" "0"))
  expect "a property given twice is accepted" (isLeft (parseTable (table (film "4" good "0" ++ "," ++ film "4" good "0"))))
  let differences codes rows offset def = do
        settings <- parsed "4" codes "0"
        records <- manifest offset def
        pure (checkImage (image4 (image rows)) records settings)
      agrees = (== Right [])
  expect "the image's own values are reported" (agrees (differences good [0, 1] "138" "0x0"))
  let unsaved = good ++ ", \"unsaved\": {\"sepia\": {\"row\": 2, \"code\": 2}}"
  expect "an unsaved choice is reported" (agrees (differences unsaved [0, 1, 2] "138" "0x0"))
  expect "an unsaved choice may be stored" (fmap (isInfixOf "Codes::Listed(&[PROVIA, MONO])" . render) (parsed "4" unsaved "0") == Right True)
  expect "an unsaved choice has no name for the screens" (fmap (isInfixOf "SEPIA: StoredCode = StoredCode(2)" . render) (parsed "4" unsaved "0") == Right True)
  expect "a wrong code is not reported" (not (agrees (differences "{\"provia\": {\"row\": 0, \"code\": 0}, \"mono\": {\"row\": 1, \"code\": 7}}" [0, 1] "138" "0x0")))
  expect "a choice the table does not name is not reported" (not (agrees (differences good [0, 1, 2] "138" "0x0")))
  expect "another field is not reported" (not (agrees (differences good [0, 1] "137" "0x0")))
  expect "another default is not reported" (not (agrees (differences good [0, 1] "138" "0xb")))
  putStrLn "settings-table tests passed"
