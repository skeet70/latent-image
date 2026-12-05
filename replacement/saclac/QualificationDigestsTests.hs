module Main (main) where

import qualified Crypto.Hash.SHA256 as SHA256
import qualified Data.ByteString as B
import qualified Data.ByteString.Lazy as BL
import qualified FujiAF.Host as H
import Numeric (showHex)
import System.Environment (getArgs)

expected :: [(String, String)]
expected =
  [ ( "saclac-image.elf"
    , "9be0bb2955423dde24c492313a434b9b262a0c870b0f5bbc6faad743110773e8"
    )
  , ( "saclac-image.symbols"
    , "497f4746c64652c015cf7e670f00a3159b1e054761505db8a85ee0df04f0215e"
    )
  , ( "saclac-image-wrong-driver-store.symbols"
    , "497f4746c64652c015cf7e670f00a3159b1e054761505db8a85ee0df04f0215e"
    )
  , ( "saclac-image-wrong-wake-publication.symbols"
    , "497f4746c64652c015cf7e670f00a3159b1e054761505db8a85ee0df04f0215e"
    )
  ]

main :: IO ()
main = do
  paths <- getArgs
  H.ensure (length paths == length expected) "expected four artifact paths"
  mapM_ check (zip expected paths)
  where
    check ((label, want), path) = do
      got <- hexDigest <$> BL.readFile path
      H.ensure (got == want) (label ++ " digest " ++ got ++ " /= " ++ want)

hexDigest :: BL.ByteString -> String
hexDigest = concatMap byte . B.unpack . SHA256.hashlazy
  where
    byte value =
      let digits = showHex value ""
      in if length digits == 1 then '0' : digits else digits
